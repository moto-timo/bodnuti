# Design: bodnuti — automated patch review for Yocto Project / OpenEmbedded

## 1. Overview

bodnuti reviews patches sent to the Yocto Project and OpenEmbedded mailing
lists, in the spirit of [sashiko](https://sashiko.dev) for the Linux kernel.

Sashiko is an LLM-first reviewer. OpenEmbedded already has deterministic
checkers that catch most of the mistakes that come up in review again and
again: missing `Signed-off-by`, missing or malformed `Upstream-Status`,
undocumented `LIC_FILES_CHKSUM` changes, and recipe style problems. bodnuti
starts there. Phase 1 runs those checkers on a patch series and produces one
structured report. LLM review comes later and builds on that report.

### 1.1 Goals (phase 1)

1. `bodnuti check <input>` takes a lore Message-ID, a URL, or local mbox files.
   It runs **patchtest**, **oelint-adv** and a shell linter on recipe
   patches, and the upstream Sphinx checks on documentation patches. It emits
   findings as JSON plus a human-readable text report.
2. Report only what the series introduces. A recipe that already had oelint
   warnings must not blame the patch author for them.
3. Reproducible execution in a Linux container. bitbake/tinfoil, which
   patchtest needs, does not run on macOS.
4. One typed `Finding` model that later stages (LLM review, email, web UI) use
   without re-parsing tool output.

### 1.2 Non-goals (phase 1)

- Watching mailing lists, a database, a web UI, or sending email.
- LLM review.
- Building recipes. The checks are static and parse-time only.
- Patchwork integration. lore and b4 are enough for input.

## 2. Lessons from sashiko

| Sashiko concept | bodnuti equivalent |
|---|---|
| `ProjectId` selects workflow and prompts | `Target` selects a layer profile (oe-core, bitbake, meta-oe, yocto-docs, …): repo URL, which checkers apply, patchtest test dir |
| lore/NNTP ingestion → `patch.rs` series model | `b4 am` → mbox per series; phase 2 adds lore polling |
| `baseline.rs`: find the commit the series applies to | Branch from the subject tag (`[scarthgap]`, `[walnascar]`, default `master`); `git am --3way` against that branch tip |
| Pre-existing vs. introduced bugs (`DESIGN_SEPARATE_PREEXISTING_BUGS.md`) | Delta mode: run oelint on base and head, report only new findings |
| Review JSON (`--agent` output) | `Report { series, findings, tool_errors }` JSON |
| `git_cmd` constructors that strip `GIT_DIR` | Same rule from day one: one place spawns git |

Deliberately **not** carried over: the multi-stage workflow engine, AI
providers, SQLite, axum, and email routing. Phase 1 needs none of them, and
phase 3 (§6) replaces the multi-stage engine with a single call per patch.

## 3. Architecture

```
bodnuti check <msgid|url|mbox...> [--target oe-core] [--branch master] [--json]
        │
        ▼
  ┌──────────┐   b4 am -o <tmp> <msgid>    ┌──────────────┐
  │  input   │ ──────────────────────────▶ │ Series       │ N patch files + cover
  └──────────┘                             └──────┬───────┘
                                                  ▼
  ┌──────────────────────────────────────────────────────────┐
  │ workspace: <cache>/repos/<target> mirror (git fetch)     │
  │            git worktree add <tmp>/wt <branch tip>        │
  └──────┬───────────────────────────────┬───────────────────┘
         ▼                               ▼
  ┌──────────────┐        ┌──────────────────┐        ┌──────────────┐
  │ patchtest    │        │ oelint-adv       │        │ shellcheck   │
  │ per patch    │        │ base vs. head    │        │ base vs. head│
  └──────┬───────┘        └────────┬─────────┘        └──────┬───────┘
         └─────────────────────────┼─────────────────────────┘
                        ▼
              Vec<Finding> → Report → JSON / text
```

### 3.1 Crate layout

One binary crate, small on purpose:

```
src/
  main.rs        clap CLI, wires the steps
  series.rs      fetch via b4, load mbox files, parse subject tags (branch, vN, n/m)
  git.rs         the only place that spawns git (strips GIT_DIR & friends)
  workspace.rs   mirror cache + per-run worktree, apply series with git am
  target.rs      Target enum: repo URL, applicable checkers, list address
  finding.rs     Finding, Severity, Tool, Report
  patchtest.rs   run patchtest, parse PASS/FAIL/SKIP lines
  oelint.rs      run oelint-adv, parse, delta
  shell.rs       extract shell from tasks and scripts, run shellcheck, parse, delta
  docs.rs        Sphinx build, sphinx-lint, check-glossaries, Vale; parse, delta
  report.rs      text rendering
```

Dependencies: `clap`, `serde`/`serde_json`, `anyhow`, `tempfile`. All external
tools (git, b4, patchtest, oelint-adv) are subprocesses. There is no async
runtime: the work is sequential subprocess calls, so tokio adds nothing yet.

### 3.2 Finding model

```rust
pub enum Tool { Patchtest, Oelint, Shellcheck, Sphinx, SphinxLint, Glossary, Vale, Llm }  // Llm: phase 3 only
pub enum Severity { Error, Warning, Info }

pub struct Finding {
    pub tool: Tool,
    pub check: String,          // "test_upstream_status_presence_format", "oelint.var.mandatoryvar.SUMMARY"
    pub severity: Severity,
    pub patch: Option<usize>,   // 1-based index in the series; None = whole series
    pub file: Option<PathBuf>,  // repo-relative
    pub line: Option<u32>,
    pub message: String,
}

pub struct Report {
    pub series: SeriesInfo,     // subject, msgid, version, branch, base commit
    pub findings: Vec<Finding>,
    pub tool_errors: Vec<ToolError>, // a checker crashed: not the author's fault, never silently dropped
}
```

`check` stays a `String`. The check IDs belong to the upstream tools, and an
enum would go stale on every oelint-adv release.

### 3.3 patchtest

patchtest (`openembedded-core/scripts/patchtest`) is a unittest runner. Tests
live in `meta/lib/patchtest/tests/`:

- `test_mbox.py`: Signed-off-by, shortlog format and length, target mailing
  list, merge on HEAD, bugzilla format, author, AUH rules.
- `test_patch.py`: `Upstream-Status`, Signed-off-by and `CVE:` tags in added
  `.patch` files.
- `test_metadata.py`: LICENSE / LIC_FILES_CHKSUM / SUMMARY presence,
  SRC_URI leftovers, CVE_CHECK_IGNORE. These need **tinfoil**, so they need an
  initialized build directory.
- `test_python_pylint.py`: pylint delta on changed `.py` files.

Invocation (implemented), once for the whole series:

```
python3 <oe-core>/scripts/patchtest --directory <patches> --repodir <shared clone> \
        --testdir <oe-core>/meta/lib/patchtest/tests --base-commit <base> \
        --pattern 'test_[mp][ab]*.py' --log-results
```

- The pattern selects exactly `test_mbox.py` and `test_patch.py`.
- patchtest creates and deletes branches in `--repodir`, so it gets a
  `git clone --shared` rather than the user's checkout.
- Results are read from the per-patch `<n>.patch.testresult` files, whose
  lines have the form `{PASS|FAIL|SKIP}: <description>[: <issue>] (<test.id>)`.
  `FAIL` becomes a `Finding`; `PASS` and `SKIP` are counted.
- The exit status is useless: it is 2 whenever the pre-merge phase finds no
  tests, whether the tests pass or fail. A traceback on stderr, or a patch
  with no result lines, is a `ToolError`, never a clean pass.

Which suite applies to which target: patchtest's suite is written for oe-core,
bitbake and docs (`test_target_mailing_list` knows those). For other layers
(meta-oe and others), phase 1 runs only `test_mbox` and `test_patch`
(`--pattern`). Those are layer-agnostic. `test_metadata` needs the layer in
`bblayers.conf` and is turned on per target later.

**The metadata suite is deferred.** It was prototyped in a container
(October 2026). The prototype ran OE-Core plus meta-selftest, a bitbake
checkout matching the base date, the Yocto host packages, and no network:

- It works: a full parse and the suite took about 18 s on a warm cache.
- It needs `BB_NO_NETWORK = "1"` and an empty `CONNECTIVITY_CHECK_URIS`, or
  the sanity checker fails without network access.
- It needs a case-sensitive TMPDIR, so a container volume, not a macOS bind
  mount.
- patchtest must come from `--oecore`, not from the tree at the base: older
  patchtest crashes on a detached HEAD.
- It only sees recipes the default MACHINE parses. On the barebox benchmark
  commit it reported "No modified recipes", because target barebox is skipped
  for qemux86-64.

Its unique checks are therefore partly blind, and bodnuti already covers the
rest at no cost:

- LICENSE and SUMMARY presence: oelint-adv's mandatory-variable rules.
- Leftover patch files: bodnuti's own check (§3.4a), which works for every
  recipe.

Two more of its checks read only the diff and the commit message: line
length, and LIC_FILES_CHKSUM changes not mentioned in the commit message.
A third, CVE_CHECK_IGNORE use, can be made from the diff instead of through
tinfoil. bodnuti makes all three itself (§3.4b).

### 3.4 oelint-adv

oelint-adv lints `.bb`, `.bbappend`, `.bbclass`, `.inc` and `.conf` files
statically. It does not need bitbake.

1. Collect the metadata files the series touches, from the patches' own
   `diff --git` lines, so the base can be linted before anything is applied.
   Renames are followed across patches: a recipe upgrade renames the recipe,
   and its base findings must be compared under the new name.
2. Run on **base** and on **head** (implemented):
   `oelint-adv --quiet --relpaths --release <branch|latest> --outputformat gitlab-codequality --output <file> <files>`
   - oelint-adv reports nothing for a `.inc` or `.conf` file on its own. Each
     is linted through a stub, outside the tree, that `require`s it: a stub
     distro or machine configuration for files under `conf/distro/` or
     `conf/machine/` (in a second run with `--mode all`, whose duplicate
     findings from both branches of a conditional are dropped), else a stub
     recipe. Through a recipe, each `RECIPE_MAINTAINER:pn-<recipe>` line of
     `maintainers.inc` would be reported by `oelint.vars.specific`.
   - oelint-adv also reports problems in classes and includes a recipe pulls
     in. Only findings in touched files are kept.
   - Paths are canonicalized first: on macOS `/var` is a symlink, and a
     mismatch turns repository paths into `../../var/...`.
3. Delta: a head finding is new when its `(path, id, msg)` key does not occur
   in the base set. Line numbers are left out of the key because patches move
   lines. The key is a multiset: three base copies against four head copies
   gives one new finding.
4. Map the file of each new finding to the patch in the series that last
   touched it, for attribution.

oelint-adv is stricter than oe-core's actual review norms. A built-in
suppression list (implemented) removes the rules that fired on 25
consecutive merged OE-Core commits:

- variable ordering, FILES and SECTION overrides, indentation, and
  out-of-context variables;
- `homepageping`, which needs the network and gives results that vary
  between runs;
- `bbclass.underscores`, an artifact of the stub recipe.

On the next 25 commits, held out from that choice, 23 are clean. The aim is
that maintainers trust the output, not maximum coverage.

### 3.4a Leftover patch files (implemented)

When a series removes `file://NAME` from a recipe, include or append, no
metadata file in that recipe directory still uses it, and the file is still
in the directory, bodnuti reports a leftover. It reads the diff and the
tree, needs no bitbake, and works for every recipe whatever MACHINE parses
it.

### 3.4b Line length, license changes and CVE_CHECK_IGNORE (implemented)

patchtest's metadata suite is deferred (§3.3), so two of its tests that
read no recipe go unchecked. Both failed series that bodnuti had passed:
`test_max_line_length` on `python3-uvloop: enable ptest` (November 2026,
a 333-character line in `run-ptest`), and
`test_lic_files_chksum_modified_not_mentioned` on the `libxml-parser-perl`
and `libtimedate-perl` upgrades in the same month. Neither test calls
tinfoil. Only the suite's shared setup does, and the license test uses its
result only to skip a series that modifies no recipe.

bodnuti makes both checks itself, in a module `metadata`, beside the
leftover-file check (§3.4a) and for the same repositories (`Kind::Layer`).
Each reads one patch's diff and commit message, so it needs no tree, no
bitbake and no container, and runs no code from the patch. A finding comes
from the diff alone, so it is new by construction: there is no base run to
compare against, as with patchtest's own findings.

**Line length.** An added line in a file whose name does not end in
`.patch`, longer than 200 characters without its leading `+`, is a finding:
`bodnuti.metadata.line-length`, an error, with the file and the line number
in the patched file taken from the hunk header. One finding per line, so
the author sees every line to fix, where patchtest stops at the first.

patchtest's own rule differs in two ways, both from its pattern
`pyparsing.Regex(r'\+ ')`, which matches `+ ` anywhere in a line, not a `+`
at its start:

- It measures any diff line that contains `+ `: added, removed, context
  and the `+++ b/` header. A long context line with `a + b` in it fails a
  patch that did not write it.
- It skips an added line with no `+ ` in it, such as an unindented
  `+DESCRIPTION = "..."` that has no `+ ` later in its text.

bodnuti checks every added line and nothing else: what the author wrote is
what they can shorten. The cost is the rare line patchtest fails and bodnuti
does not, a long removed or context line containing `+ `, which the author
did not write and patchtest reports by mistake. bodnuti does not copy
patchtest's mistakes to predict its mail line for line.

**License changes.** A patch that adds or removes a LIC_FILES_CHKSUM line in
a `.bb`, `.bbappend` or `.inc` file that exists at the base, and whose
commit message has no line starting `License-Update:`, gets the finding
`bodnuti.metadata.license-update`, an error, on that file. A line counts
when its text after the `+` or `-` starts with `LIC_FILES_CHKSUM`, or when
it contains `;md5=` or `;sha256=`. Those parameters occur only in
LIC_FILES_CHKSUM: SRC_URI uses `sha256sum`. That matches a checksum changed
on a continuation line of a multi-line value too. patchtest's pattern
`AtLineStart("+LIC_FILES_CHKSUM")` misses that case, though it is the
usual shape of a license change. A recipe that the patch adds is not
checked, as patchtest skips it too: a new recipe has no license to update.

The finding names the patch, so in a series it is that patch's message that
must carry the tag. patchtest gets one patch per mbox from bodnuti and
behaves the same way.

**CVE_CHECK_IGNORE.** Nanbield deprecated CVE_CHECK_IGNORE for CVE_STATUS.
patchtest's `test_cve_check_ignore` parses each modified recipe and fails
when the variable is set, except on kirkstone and dunfell, where it is still
the variable to use. bodnuti reports an added line in a `.bb`, `.bbappend`
or `.inc` file that assigns CVE_CHECK_IGNORE, with any override, flag or
operator, as `bodnuti.metadata.cve-check-ignore`, an error, with the file
and line. It skips a series whose oelint-adv release (§3.4) is kirkstone or
dunfell. Unlike patchtest it does not report a value the recipe already
had, or one set in a file the patch does not touch, such as an included
`.inc`: only what the patch adds is the author's to fix.

Both checks are tested on the real mail that failed: the `python3-uvloop`
and `libtimedate-perl` patches go into `tests/fixtures/`, each with a
corrected copy that must pass.

### 3.5 Shell

Shell task functions and shipped scripts run under `/bin/sh`. That is dash
on many build hosts and BusyBox ash on many targets, and bashisms that pass
on the author's bash host break there. These are a common class of real
OE defect.

1. Collect shell the series touches:
   - shell task functions (`do_*`, `pkg_*`) in changed `.bb`, `.bbappend`,
     `.inc` and `.bbclass` files, extracted with a small BitBake-aware
     scanner;
   - changed files under `files/` or a recipe directory that have a shell
     shebang.
2. Prepare metadata shell (implemented): blank every line outside shell
   functions so line numbers stay the file's own, rename BitBake function
   names (`do_install:append`) to valid shell names, track here-documents
   (their bodies may start a line with `}`), replace inline Python `${@...}`
   with a variable expansion, and exclude SC2154 (unassigned variable),
   because BitBake expands its variables before the shell runs.
3. Run `shellcheck --format=json1 --severity=warning --shell <sh|dash|bash> -`
   on stdin, on base and head, using the same delta rule as oelint (§3.4). It
   runs from the pinned `koalaman/shellcheck:v0.12.0` image. A shellcheck
   parse error means nothing in that input was checked, so it is a
   `ToolError`.

The scanner is heuristic and does not parse BitBake fully. A task it cannot
extract is skipped and logged, never reported as a finding.

### 3.6 Documentation (yocto-docs, BitBake manual)

yocto-docs (`documentation/`) and the BitBake user manual (`doc/` in the
bitbake tree) are Sphinx projects in reStructuredText. Recipe checkers do
not apply to them. These checks do, all taken from the upstream
`documentation/Makefile` (yocto-docs master `7b54854d1`, 2026-10-23) rather
than invented. `make checks` runs the glossary and confusables checks,
`make sphinx-lint` and `make stylecheck` run the other two. bodnuti reads
the target list from the Makefile at the base commit, so a check upstream
adds later is not silently missed:

| Check | Command | Catches |
|---|---|---|
| Build | `sphinx-build -W --keep-going -j auto -w <log>` (the Makefile's `SPHINXOPTS`), html builder | every Sphinx warning: broken `:ref:` and `:doc:` targets, `:term:` references to variables missing from `ref-manual/variables.rst`, unknown roles and directives, toctree errors, duplicate labels |
| Lint | `sphinx-lint` | rST syntax: malformed roles, stray or unbalanced backticks, bad indentation of directives |
| Glossary | `tools/check-glossaries --docs-dir .` | glossary entries out of order or missing from the index |
| Confusables | `tools/check-confusables --docs-dir .` (added upstream 2026-08) | non-ASCII typographic characters pasted from editors: curly quotes, non-breaking spaces and similar characters that break tooling |
| Style | `vale --no-wrap` with the repository's `.vale.ini`, excluding `migration-guides/release-notes-*.rst` as the Makefile does | prose style (RedHat, proselint, write-good, alex, Readability, Joblint) |

The BitBake manual's `doc/Makefile` defines only the `-W` build. For
bitbake, bodnuti runs the build and `sphinx-lint`, and skips the glossary,
confusables and Vale checks. Those are yocto-docs tooling, and holding the BitBake
manual to them would invent rules its maintainers never adopted.

Every check runs on base and head, and only new results are reported, using the
delta rule of §3.4. Sphinx warnings are keyed by file, warning text and
target, ignoring line numbers. Vale is far noisier than the others, so by
default only `error`-level alerts are reported. `suggestion` and `warning`
alerts are counted in the summary but are not findings.

The base build runs once per base commit, and its warning log and doctrees
are cached. A patch that touches no `.rst`, `conf.py`, template or static
file skips the docs checks.

Patchtest still applies to documentation patches: its mbox and patch tests
(Signed-off-by, shortlog, target list) are repository-agnostic, and
`test_target_mailing_list` already knows the docs list. Its `test_metadata`
tests do not apply.

### 3.7 Execution environment

A `Containerfile` (Debian/Ubuntu base) bundles:
the bodnuti binary, git, b4, shellcheck, Vale, Python with oelint-adv,
Sphinx, sphinx-lint and Vale (all listed in yocto-docs' `Pipfile`; bodnuti
pins exact versions itself), the patchtest
requirements (`meta/lib/patchtest/requirements.txt`), and the bitbake host
dependencies. Repos and build directories live on a mounted cache volume. On
macOS, the documented path is `podman run … bodnuti check <msgid>`. Native
Linux can run the binary directly.

### 3.7a Building natively for arm64: image, wheels and CI (implemented)

`image.yml` builds the published image for amd64 and arm64 in one job on
an `ubuntu-24.04` runner, with arm64 under QEMU. Since 0.6.2 the image
stage that builds trivy compiles all of trivy from source, and the build
stage now compiles aws-lc-sys for ureq; under emulation, the image job of
the 0.6.2 dry run took more than twice the 17 minutes of 0.6.1's. Every
push to `main` that changes the image pays that, and a release pays it
twice: once for the dry run and again for the tag.

GitHub's `ubuntu-24.04-arm` runners are native arm64 and free for public
repositories. Building each platform on its own architecture removes QEMU
from the whole build, not just one stage. The aarch64 wheel and CI's
image job move to them too, for a different reason: what the worker runs,
the arm64 image, is never built or tested before it is merged (below).

**Jobs.** `image.yml` stays the one reusable workflow that Release and
Main image call, with the same inputs, and becomes two jobs:

1. `build`, a matrix over `{arch: amd64, runner: ubuntu-24.04}` and
   `{arch: arm64, runner: ubuntu-24.04-arm}`. Each leg builds
   `linux/<arch>` from the `Containerfile` with buildx. When `publish` is
   set, it pushes the image by digest only (`push-by-digest=true`, no tag),
   attests the build provenance of that digest, and uploads the digest as
   an artifact `digest-<arch>`. When it is not set, the leg only builds,
   so a dry run still proves that both platforms build.
2. `merge`, on `ubuntu-24.04`, needs both legs and runs only when
   `publish` is set. It downloads the two digests and makes the
   multi-platform index with `docker buildx imagetools create`, tagged with
   every tag of the `tags` input. Then, as the single job does today, it
   attests the build provenance of the index digest, signs the index with
   cosign, makes the per-platform SPDX SBOMs from the pushed index with
   trivy, attests them, and uploads them as `sbom-image`.

**What stays the same.** The provenance, the SBOM attestations and the
cosign signature are still made by `image.yml`, so the certificate still
names that workflow and SLSA Build Level 3 holds as it does now (STATUS.md,
"bodnuti releases"). Users verify as before: `gh attestation verify
--signer-workflow` and the `cosign verify` of README and DEPLOY.md check
the index digest that a tag resolves to. The per-platform provenance of
the build legs is added on top of that, so a platform's manifest digest
verifies too, as it does not today.

A tag moves only when both platforms built and the index was pushed, as
now: if one leg fails, `merge` does not run, and nothing is tagged. The
leg that succeeded leaves an untagged manifest in the registry, as a
cancelled build can today.

**Wheels.** `wheels.yml` cross-compiles the aarch64 wheel with maturin
in the manylinux 2_28 container on `ubuntu-24.04`. That takes about two
and a half minutes and needs no emulation, so speed is not the reason to
move it. Neither wheel is run before it is attested and published, and
the aarch64 one cannot be, on an x86_64 runner. Each matrix leg therefore
names its runner, `ubuntu-24.04` for x86_64 and `ubuntu-24.04-arm` for
aarch64, builds natively in its manylinux container as now, and then
installs the wheel into a fresh venv and runs `bodnuti --version` before
attesting it, as CI's `Linux wheel` job already does for x86_64. A
wheel that does not start fails the run instead of reaching the GitHub
release. The comment that blames manylinux2014's
cross compiler for aarch64's 2_28 goes; 2_28 stays, as moving back to
manylinux2014 would buy glibc 2.17, which no Yocto build host needs.
The provenance of the wheels is unchanged.

**CI.** CI's `image build and scan` job builds the image for amd64 with
`docker build`, starts bodnuti and every checker in it with `--version`,
and scans it with `make audit-image`, on every pull request, every push
to `main` and in the daily scan. arm64 is never built there, so a break
only on arm64, such as a Python package without an aarch64 wheel or a
compile failure in a native stage, first shows in the Main image build
after the merge, which neither starts the image nor scans it before it is
tagged `main`. The job becomes a matrix over `ubuntu-24.04` and
`ubuntu-24.04-arm` with the same three steps, so each pull request builds,
starts and scans the image the worker runs, and the daily scan covers the
arm64 image's packages too. It stays `docker build` on each runner, with
no buildx and no push.

**What it gives up.** The two platforms are built on two runner images
instead of one. `ubuntu-24.04-arm` is a partner image with fewer tools
installed than `ubuntu-24.04`, but the build needs only Docker, buildx and
the checkout.

The arm64 runners for public repositories are a shared pool, and a job can
wait in the queue for one when demand peaks, where QEMU on an
`ubuntu-24.04` runner never waits longer than amd64 does. A queued job
delays the release, the `main` image or a pull request's checks but does
not fail them; each arm64 job gets a `timeout-minutes` so that a stuck one
fails the run instead of holding it for hours. Pull requests from forks
run on the same runners, which are free for them too. The first runs
measure it: the Release dry run records how long the arm64 jobs queued and
built, and if queueing turns out to cost more than emulation saves, the
change is reverted.

The legs share no build cache, and none is added: a cache shared across
runs would let one run's output feed the next, and a release build should
start from nothing.

**Out of scope.** The other CI jobs (fmt, clippy and test, the build on
rust-version, the plugin tests, the scans of the sources, fuzzing) stay on
amd64. What differs by architecture is whether the binary and the
checkers build and start, which the arm64 image job covers.

**Changes.** `image.yml`, `wheels.yml` and the image job of `ci.yml` as
above, and `.github/install-scanners.sh` fetches the arm64 trivy and
gitleaks on an arm64 runner; the QEMU comments in `image.yml` and
`main-image.yml` go, and `main-image.yml`'s `cancel-in-progress`, kept
because the build was slow, stays, as a newer push still makes an older
image obsolete. STATUS.md describes how the image and the
wheels are built. To roll back, revert the commit: the image and wheels a
user verifies have the same shape either way.

### 3.8 Untrusted input

Patches come from arbitrary senders. Phase 1 never executes patched code:

- `git am` only writes files.
- oelint-adv parses statically.
- patchtest's `test_metadata` runs **tinfoil**, which executes inline Python
  (`${@...}`) and anonymous functions from the patched recipes. That is code
  execution from untrusted mail. So `test_metadata` runs only in the
  container, with no network (`--network none` after the fetch step), a
  read-only root, and an unprivileged user. Running it unconfined on a host is
  not supported.
- Building documentation executes Python from the tree under test:
  `conf.py`, any Sphinx extension it loads, `set_versions.py` and
  `tools/check-glossaries` and `tools/check-confusables`. A patch that
  changes them changes what runs.
  The docs checks therefore run in the same confined container as
  `test_metadata`. The helper scripts (`set_versions.py`,
  `check-glossaries`, `check-confusables`) are always taken from the base
  commit, never from the
  patch. A patch that modifies `conf.py` or an extension is reported as
  such, and its head build runs only inside that container.
- Subject text, file names, and Message-IDs go to subprocesses as argv
  elements, never through a shell.

### 3.9 Rust and Python

The OE tooling bodnuti drives is Python: patchtest, oelint-adv, bitbake and
tinfoil, Sphinx. bodnuti stays a Rust program that runs them as
subprocesses. The places where PyO3 or maturin could join the two were
weighed as follows.

| Option | Gives | Decision |
|---|---|---|
| maturin `bindings = "bin"`: ship the bodnuti binary in a Python wheel | `pip install bodnuti` into the same venv as oelint-adv and patchtest's requirements; no Rust toolchain needed to install | **Adopt** at the end of phase 1: a `pyproject.toml` and wheel builds in CI |
| PyO3 extension module exposing `check()` and the series parser | Python callers (the patchtest service, Patchwork hooks, autobuilder scripts) use bodnuti as a library | **Defer** until such a caller exists |
| Embedding oelint-adv through PyO3 | Saves about 1-2 s of Python start-up per run; no JSON parsing | **Reject.** It ties the build to Python headers and versions, and an oelint-adv crash or hang would take bodnuti down. Untrusted patch input is safer behind a process boundary |
| Embedding patchtest, bitbake or tinfoil | Same, plus structured unittest results | **Reject.** They are GPL-2.0-only, and tinfoil executes code from the patch, which must stay in the confined container (§3.8) |

## 4. Output

JSON (`--json`) is the `Report` serialized. The text report follows
patchtest's existing mail style, so list readers recognise it:

```
bodnuti: [PATCH v2 3/5] curl: upgrade 8.9.1 -> 8.10.0
  base: openembedded-core master @ 39b27e524f

  FAIL patchtest  Upstream-Status presence (patch 2/5)
       meta/recipes-support/curl/files/fix-build.patch: Upstream-Status is missing
  WARN oelint     oelint.vars.srcurichecksum (patch 3/5)
       meta/recipes-support/curl/curl_8.10.0.bb:12: ...

  patchtest: 41 pass, 1 fail, 6 skip   oelint: 1 new (3 pre-existing, not shown)
```

Exit codes: 0 means clean, 1 means findings, 2 means a tool error or bad
input. This lets CI and scripts gate on the result.

## 5. Phases

1. **Deterministic checks (this document):** `bodnuti check`, container, JSON
   and text output.
2. **Watch and report:** poll lore for new series on each list, check them
   in the phase 1 sandbox, and publish static reports on bodnuti.dev. See
   [`PHASE2.md`](PHASE2.md). Email replies stay opt-in per list, start in
   dry-run, and need the list owners' agreement.
3. **LLM review at a low token rate:** see §6, and [`PHASE3.md`](PHASE3.md)
   for the design being built, on open-weight models.

## 6. Phase 3: LLM review at a low token rate

### 6.1 Why not sashiko's pipeline

Sashiko's `yoctoproject` workflow was measured on OE-Core patches at about
340k input and 49k output tokens per patch: roughly $2.20 at Opus 5.5 API
rates at default effort, and an estimated $1.40 at low effort. The input
comes from fan-out:

- 5-8 analysis stages run in parallel;
- each stage resends the system prompt, the diff and the prefetched source;
- each stage takes several tool-call turns, and every turn resends the whole
  context;
- pre-screen, planning, verification, up to 10 post-verification stages, a
  report and a summary come on top.

The OE lists carry about 5,100 patches a month (sampled from lore, October
2026, excluding replies and cover letters). At sashiko's rate that is
$7,000-11,000 a month at API rates.

### 6.2 Layers

Each layer runs only when the layers before it leave something to judge.

| Layer | What it does | Tokens per patch |
|---|---|---|
| 0. Skip duplicates (phase 2) | Skip patches whose `patch-id` was already checked; treat AUH upgrade patches as a known pattern | 0 |
| 1. Deterministic checks (phase 1) | patchtest, oelint-adv, shellcheck; for documentation, Sphinx `-W`, sphinx-lint, check-glossaries and Vale; new findings only | 0 |
| 2. Context gathering | Collect what an agent would fetch with tools: the touched recipe whole, its `.inc` and `.bbappend` files, the classes it inherits, and `git grep` hits in the layer for each changed function and variable name, under a fixed size cap | 0 |
| 3. One review call | One request per patch, no tools, structured JSON output. The system prompt and the OE guides come first and are cached. Then come the diff, the layer 2 context, and the layer 1 findings stated as facts the model must not repeat | ~15k in, ~1.5k out |
| 4. Escalation | Only for patches touching classes, `lib/oe`, `bitbake.conf` or a CVE fix, or when layer 3 reports low confidence: one Opus call with at most 5 tool turns | ~60k in, ~5k out, on ~10-20% of patches |

Layer 3 has no pre-screen, no planning call and no per-stage fan-out. The
guides it needs are chosen deterministically from the file types the patch
touches (recipe, class, Python, shell, patch file, docs). For
documentation, the guide covers what the build cannot check: technical
accuracy against the current code (a variable's default, a class's
behaviour, a command's options), and whether the change reaches every
release-specific page it should, such as the migration guide for a
behaviour change.

### 6.3 Cost

About 5,100 patches a month, at the API rates cached on 2026-10-06.

| Layer 3 model | Per patch | Per month | With Batch API (-50%) |
|---|---|---|---|
| Claude Haiku 5.5 ($0.10 / $0.50 per MTok) | ~$0.002 | ~$12 | ~$6 |
| Claude Sonnet 5.5 ($2 / $10) | ~$0.045 | ~$230 | ~$115 |
| Claude Opus 5.5, low effort ($4 / $20) | ~$0.12 | ~$600 | ~$300 |
| + layer 4, Opus 5.5 on 15% of patches | +~$0.05 on average | +~$260 | +~$130 |

The token counts per patch are estimates until §6.5 measures them. The Batch
API is acceptable because a web report can arrive hours after the patch.

### 6.4 What this gives up

- **No verification pass.** Sashiko's verification stages exist to filter
  false positives. Without them, layer 3 output will be noisier. A second
  short call per finding ("is this real, given this context?") is the
  cheap substitute, if measurement shows it is needed.
- **Weaker cross-file reasoning.** Missed callers and missed sibling
  recipes are only found if layer 2's grep brought the right files in.
  Layer 4's tool turns are the fallback for risky patches.

### 6.5 Measurement before building

Score layers 1-3, on each candidate model, against sashiko's
`benchmarks/benchmark_yoctoproject_tiny.json`: ten OE-Core defects, each
with an upstream `Fixes:` commit. Record the detection rate, the false
positives per patch, and the tokens per patch. Compare them with sashiko's
`yoctoproject` result on the same corpus. Pick the cheapest configuration
whose detection rate is within reach of sashiko's. Then confirm it on a
held-out set chosen after the prompts are frozen, so the result is not tuned
to the corpus.

### 6.6 Untrusted input in prompts

Patch text, commit messages and file contents go into the prompt, and any of
them can contain instructions aimed at the model. Layer 3 has no tools, so
the worst case is a wrong or missing finding, never an action. Layer 4's
tools are read-only git queries confined to the worktree. Both layers put
untrusted content inside clearly delimited blocks, and the system prompt says
that text inside them is data. Findings are validated against the JSON
schema, and a finding that cites a file or line not present in the patch or
the layer 2 context is dropped.

### 6.7 Implementation

Superseded by [`PHASE3.md`](PHASE3.md): layers 3 and 4 run on
open-weight models behind an OpenAI-compatible endpoint (a hosted
open-weight endpoint such as FriendliAI, or a model host), not on the
Claude API. Phase 3 still does not reuse sashiko's engine.

## 7. Testing

- Parser unit tests on captured patchtest and oelint-adv output: PASS, FAIL,
  SKIP, a traceback-only error, and the empty-output case.
- A delta unit test: findings that moved lines are not reported, and
  duplicates are counted as a multiset.
- One end-to-end fixture: a small oe-core series with a known missing
  `Upstream-Status`, run in the container (CI only, `#[ignore]` locally).

## 8. Open questions

1. **License:** Apache-2.0 (matches sashiko) or MIT? patchtest is GPL-2.0-only.
   bodnuti calls it as a subprocess and does not link it, so any license works.
2. **oelint-adv rule profile:** which IDs to suppress for oe-core by default?
   Proposal: start from a run over the last ~200 merged oe-core commits and
   suppress any ID whose findings maintainers merged anyway.
3. **meta-patchtest guest mode:** upstream's "guest" mode runs patchtest in a
   QEMU image. Is the container (§3.7) isolation enough for the tinfoil
   step, or should phase 2 adopt the guest image?
4. **Branch detection:** subject tags cover `[scarthgap]`-style stable patches.
   Is a fallback to `git am --3way` on master plus a "did not apply" finding
   enough, or does phase 1 need sashiko-style baseline search?
5. **Layer 3 model:** Haiku 5.5 for every patch, with Opus 5.5 escalation,
   or Sonnet 5.5 for every patch? §6.5 decides; the default is the cheapest
   configuration that measurement supports. Since decided: an open-weight
   model (`PHASE3.md`); which one is `PHASE3.md` §8.
6. **Escalation rule:** is a fixed path list (classes, `lib/oe`,
   `bitbake.conf`, CVE fixes) plus layer 3's own confidence enough, or does
   escalation need its own measurement?
