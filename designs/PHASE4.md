# Design draft: bodnuti phase 4, what only a model can see

Status: draft, for the maintainer to decide. Built so far: §2, the hybrid
check pass of §1.1, and the five classes of §0.1 in the prompt and the
plugin.

Phase 3 (`PHASE3.md`) sends each patch to the model once for review and
once more for each finding (the check pass). The clean retest of
27 November 2026 measured it on 13 patches of 26 November with 6 known
defects, every finding read by hand (`docs/STATUS.md`): Claude Code with
the plugin's rules, GLM-5.3 and gpt-oss-20b on a 16 GB GPU each found 4,
with 1, 2 and 4 false findings. All three found the python3-pillow test
bugs. The misses fall into two kinds:

- **Rule violations** a small model does not look for once the rules are
  out of layer 3: a package whose `LICENSE`, `FILES` and `PACKAGES`
  lines disagree (linux-firmware awinic and shikra), a ptest that needs
  a Perl module its package lacks (curl), a commit message that says the
  opposite of the change (ptest-cargo). With the rules in layer 3,
  gemma4 26B checked headers and missed the pillow bugs (`PHASE3.md`
  §5.1), so the rules cannot simply go back.
- **Defects a fixed rule can find**: a Backport URL with a truncated
  commit hash (curl). A model found it once; a check finds it every
  time, for nothing.

sashiko's Yocto workflow (moto-timo/sashiko, `yoctoproject_patch_review`)
answers the first kind with one focused stage per concern, each with only
its own guide: goal, implementation, commit hygiene, recipe metadata,
patch files, Python, reproducibility, then verification. It costs about
557k tokens a patch: every stage resends the patch, and tool loops resend
the whole conversation each turn. Phase 4 takes the focus, not the cost.

## 0. The rule: the model reviews only what no check can see

The model reports only what needs the code or its behaviour understood:
logic, tests, dependencies, whether the message matches the diff. A
header's form, a missing field and style are never the model's: if
maintainers act on such a pattern it becomes a check (§2), and if they
do not, nobody reports it.

The clean retest bears this out. Every real defect a model found needed
the code read (the pillow imports, curl's ptest module, ptest-cargo's
message, awinic's licenses); the two findings master shows to be false
were format a fixed rule could test (zip's dateless `Inactive-Upstream`,
openssh's hunks without context).

- The check pass also asks whether a fixed rule could find the finding,
  and drops it if so. Such findings are kept in the log as candidates
  for checks, not shown.
- The review rules that are only about form (most of
  `rules-patch-headers.md`) leave the check pass, rule by rule, each
  becoming a check or nothing.

### 0.1 What only a model can see

A replay of 25 patches from 2026 against the 32 inline comments their
authors acted on in v2 (`train_data.py`'s rule) sorted the comments into
13 about form, 8 about logic and 11 of judgment or style ("split the
recipe", "use makefile-getvar", "pushd instead of cd /"). The checks
matched 4 of the 13 on form exactly and 2 more on the same line. The
other 7 are checks still to write (`tag=` on a git `SRC_URI`, `${PN}`
in its own ptest `RDEPENDS`, a dependency an inherited class adds, a
Pending status without a reason, an unneeded `PV`, which the model
found once). Judgment is nobody's target.

| Who | Form (13) | Logic (8) | False shown |
|---|---|---|---|
| The checks | 4, and 2 on the same line | - | - |
| Local: gpt-oss-20b finds, Qwen3.6-35B-A3B judges | 2, both also checks | 0 | 3, none on the 10 clean commits |
| gpt-oss-20b finds, GLM-5.3 judges (32 of the 35 patches) | 1 | 0 | 1 |
| Claude Code (Sonnet) with the plugin, mail only, 2 of 3 runs | 9 | 4 (6 in at least one run) | none on the 10 clean commits; not counted on the rest |

The local finder answered with an empty list on most of the logic
patches, so the gap is the finder, not the judge. Both the local setup
and Claude found a defect the maintainers missed in a clean commit:
libinput's CVE tags name 2025 where the file and the commit name 2026.

On the 8 logic patches alone, with the five classes in the prompt and
the Qwen judge:

| Finder | Layer 4 | Logic (8) | False shown | Minutes per patch |
|---|---|---|---|---|
| gpt-oss-20b | - | 0 | 3 | 8.7 |
| GLM-5.3 | - | 2 (clang, orc) | 5 | |
| gpt-oss-20b | Qwen, with tools | 1 (orc) | 3 | 12.3 |
| gpt-oss-20b | GLM-5.3, with tools | 0 | 1, and 1 arguable | 7.3 |

Layer 4 found nothing new in either setting. The orc finding came from
the finder in all three gpt-oss runs, and the judge kept it once: the
judge, not layer 4, decides what shows.

The model's target is the logic, in five classes, each needing the
intent of the code understood rather than its text matched:

| Class | Example | Why no rule finds it |
|---|---|---|
| 1. The message does not match the diff | the message promises a fallback to a full coldplug, the code ignores the status that would trigger it (initramfs-framework) | intent in prose against behaviour in code |
| 2. The effect on others | a `return` in a function that bbappends extend (kernel.bbclass); a flag that also reaches native and nativesdk builds (clang); files moved away from other machines (linux-firmware) | needs the users of the change |
| 3. A combination left out | vulkan without x11 or wayland fails to build (gstreamer1.0-plugins-bad); a dependency detected rather than set by an option, so not reproducible (orc) | needs the feature combinations played through |
| 4. Code in a carried patch or test | test modules that use `io`, `Image` and `BytesIO` without importing them (python3-pillow) | the upstream project's language, not BitBake |
| 5. A backport or CVE fix untrue to upstream | a comment that is not in the upstream commit (libjitterentropy); a patch exported before upstream took it, without upstream's trailers or its stable branch (libgpiod) | needs upstream, which the request does not carry |

Two limits:

- Some of what a model finds today a deeper check could find: a
  `LICENSE` or `FILES` for a package not in `PACKAGES` (linux-firmware
  awinic) is a rule once the recipe is parsed, and an undefined name in
  a carried Python patch is pyflakes on the patched upstream source when
  that source is at hand. By §0 these become checks.
- Class 5 needs the upstream commit fetched (§7). Until then it is not
  the model's target.

Measured per class, not as one number: the maintainers' comments of
2016 to 2025 sorted into the classes give the examples for the prompt
and the check pass, and a set to tune on; the 8 logic comments of 2026
stay unseen for the test.

The AutoBuilder failures bodnuti ties to a series (§5.7 of `PHASE2.md`)
are no test set for the model. Of the 14 series tied by a recipe they
change since October, 8 were tied by the recipe's directory only (a
python3-cython failure to a python3-subunit upgrade); the tie now
compares the recipe. The other 6 are compile and packaging failures that
only a build shows.

## 1. One question per class

Removed on 30 November 2026 with `samples`: one seeded pass gives the
same answer each time, and Qwen3.8 finds in one request the clang
defect that only the questions brought out of gpt-oss-20b, at a
quarter of the requests.

Layer 3 asks for the five classes of §0.1 in one request, and the local
finder answers most logic patches with an empty list (§0.1). sashiko
asks one stage per concern, each with only its own guide. With
`questions = true` in `[review]`, layer 3 asks once per class instead:

- Each request is the one layer 3 sends now, ending with the class to
  look for: "In this answer, report only this: <class>". With the
  question at the end, every request starts the same, so a local server
  reuses its prompt cache and a question costs about an answer, not a
  prompt.
- Classes 1 to 4. Class 5 needs upstream (§7) and is asked once that
  is built.
- The questions replace `samples` for layer 3: four different questions
  instead of three times the same one. Their findings are merged as
  samples are, and go through the check pass.
- Cost: four requests a patch. Hosted at GLM-5.3's prices about $0.08
  a patch; on a local GPU, only time, about four answers.

Measured on the 8 logic patches of §0.1, gpt-oss-20b on the workstation,
against `samples = 3`, and with `reasoning_effort = "high"` against
`"medium"`, every finding read by hand.

### 1.1 A hybrid check pass

gpt-oss-20b finds the python3-pillow bugs on a 16 GB GPU or a laptop's
integrated GPU, but its own check pass let four false findings through
where GLM-5.3's let one or two. `[review.check]` gives the check pass
its own endpoint and model: the local model reviews for nothing, and
only the findings it reports go to a hosted model to be judged. On a
laptop this also allows one sample for the review instead of three.

### 1.2 A claim that something is missing needs a tool's word

Most false findings the local judge let through on the logic patches
say that something does not exist or is not defined: python3-atomicwrites
"lives in meta-python" (it is in OE-Core), `deploydir` "is never
defined" (it is, in the context). One `grep` refutes each, and the judge
has the tool but did not call it. The check pass confirms such a claim
only with a quote from a tool's output, not from the request: the
finding is then asked again, as a misquote is, and refuted if
the second answer has no such quote either. Which claims count is the
finding's own words ("not defined", "does not exist", "missing",
"lives in"), so the rule is a fixed list, measured on the judge set
(§6) for what it refutes that is true.

## 2. Checks learned from model findings

A model finding becomes a deterministic check only when master shows
that maintainers act on it. Scanning the 3,499 patch files of
openembedded-core and meta-openembedded master:

- **A truncated Backport hash** (built, `metadata.rs`): an added
  `Upstream-Status: Backport` URL whose GitHub, GitLab or cgit commit
  hash is longer than 12 and shorter than 40 characters. One match in
  master.
- **A CVE tag naming another CVE than its file** (built): a carried
  patch named for a CVE whose `CVE:` tags name none of the CVEs in its
  name, so cve-check counts the wrong one as
  fixed. Found by model review in a merged libinput commit (the replay
  of §0.1). Of the 455 such files master added since 2024, six match,
  all slips by their subjects; none on master today.
- **`Inactive-Upstream` without a date** (dropped): 36 statuses in
  master give no `[lastcommit: ...]` or `[lastrelease: ...]`, among them
  zip's own patch, which the model had reported.
- **Hunks without context lines** (dropped): 17 accepted patch files
  have them, oe-core's tar CVE-2026-5704 regression fix among them.


Since 30 November 2026 these checks are oelint-adv rules of bodnuti's
own (`assets/oelint/bodnuti_rules/`), passed with `--customrules`: a
static test belongs in the static tool, cheaper than a model and
reusable by anyone who runs oelint-adv. They are `bodnuti.pv`,
`bodnuti.pv-redundant`, `bodnuti.git-tag` (style, not counted),
`bodnuti.cve-tag`, `bodnuti.backport-hash`, `bodnuti.features-check`,
`bodnuti.github-archive` and `bodnuti.packageconfig-auto` (style: only
upstream's build files say whether the empty side is a defect, which
the model judges). Review rules a static check now decides were
deleted from the model's prompt; an audit of all 69 found about half
static in whole or in part, the rest kept. The general rule: what a
static test can decide cheaply goes there, and the model is kept for
what needs the code understood.
## 3. Prior feedback (later)

sashiko also has a stage that reads the review comments on v1 of a series
and checks whether v2 addresses them. bodnuti already pairs a v2 with its
v1 for live verification (`PHASE3.md` §11). Left for after §1 and §2.

## 4. The Claude Code plugin

Everything in phase 4 works through the plugin as well. The `bodnuti`
skill runs bodnuti's checks in the released container image, so §2 comes
with the next release. The rule of §0 and the classes of §0.1 are in
the `yocto-review-rules` skill: it tells Claude to leave form to the
checks and which files to read for a recipe change, as it does now by
topic, so the rules are one place for both.

Claude Code keeps what it sent the model in each session's transcript,
so the replay's 105 Claude sessions show where the plugin falls short:

- Claude reaches for a shell to read upstream: 50 of its tool calls were
  shell commands the replay did not allow, among them curl for the
  upstream commit of a backport. With curl allowed and the skill naming
  the commit's `.patch` URL, Claude fetched the commit in 2 of 3 runs on
  libjitterentropy, and one run found the maintainer's point (the
  carried patch is not the commit it claims); without the URL named, in
  none.
- Fetching the commit's diff is not enough for class 5. On libgpiod
  Claude fetched it in 3 of 3 runs, found the hunks identical and
  reported nothing. The upstream maintainer asked for the patch as it
  is on the v1.6.x branch, with its `Link:` and his `Signed-off-by:`,
  which the carried patch lacks; Claude saw them missing and called it
  normal. A tool for class 5 has to show the commit's message and
  branches as well as its diff.
- A benchmark must not run with the user's own setup: every session
  carried about 48,000 characters of the user's MCP server instructions.
  `--strict-mcp-config` drops them.

## 5. Repeats across samples

Moot since 30 November 2026: layer 3 asks once.

With three samples, gpt-oss-20b showed five findings for the two
python3-pillow import bugs: some samples give no line and quote other
lines than the kept finding, so neither the 3-line rule nor a shared
quoted line matches them. Phase 3's table counts defects, not findings,
so it is unaffected. Phase 4 should merge such findings, for example by
the line the check pass quotes when it confirms them, and measure the
change with the rest.

## 6. Measurement

The same protocol as the clean retest (`RETEST-SETUP.md` in the
presentation repository): one bodnuti version for every setup, three
samples, every finding read by hand. On the fresh set of 27 November,
from which no rule or question was derived, phase 3 against phase 3
with §0 and §1, for gpt-oss-20b on the 16 GB GPU and for GLM-5.3. Each is
kept if it finds defects the code review misses without adding false
findings the check pass lets through.

The check pass is measured on its own with `check --review-findings`:
the findings of the replay that were shown and read by hand (4 true,
10 false) are judged again under each setting, such as with and
without the review rules, so a rule that misleads the judge shows.

### 6.1 The AutoBuilder as a second truth (draft)

Maintainers' inline comments are one truth; whether the patch built is
another. bodnuti already traces the AutoBuilder's builds of staging
branches to the series they carried and records the failures it can
pin on a series (`src/autobuilder.rs`, PHASE2 §5.7). The replay adds,
for each patch, what the AutoBuilder found:

- built without a failure pinned on it, failed, or never staged;
- a bodnuti finding that predicts a failure the AutoBuilder then had
  counts as confirmed, even without a maintainer comment;
- a finding that claims a build failure on a patch that built cleanly
  on every machine counts as false.

Needs `state/autobuilder/` of the worker, or the AutoBuilder's public
JSON for the replayed months, matched by patch-id.

### 6.2 Learning from each month (draft)

After each replayed month a script lists what went wrong: maintainer
comments bodnuti missed, bodnuti findings nothing confirms (neither a
comment nor the AutoBuilder), and check-pass votes that split or
failed, each with the votes' reasons from the log. Each item is traced
by hand to its cause and fixed where the cause is bodnuti's: a rule
corrected or shortened (or deleted), a check written, a tool added, a
prompt or protocol error fixed. The fix is measured on the next older
month, never on the month it came from. Rules are not rewritten by a
model on its own: they are maintainers' knowledge, and a model would
bend them to its own mistakes.

## 7. Upstream for a backport

Class 5 of §0.1 needs the upstream commit, which the request does not
carry, and Claude's transcripts (§4) show that the commit's diff alone
is not enough: libgpiod's backport matched its commit hunk for hunk,
and the maintainer's point was its missing trailers and branch.

Of the 432 `Upstream-Status: Backport` lines in the patch files of
openembedded-core and meta-openembedded, 338 give a commit URL, 271 of
them on GitHub; the rest are GitLab instances, cgit and gitweb.

For a carried patch whose header gives such a URL, bodnuti, not the
model, fetches the commit:

- The URL is from the mail, so it is matched against fixed forms
  (`https://<host>/<owner>/<repo>/commit/<hash>`, GitLab's
  `/-/commit/<hash>`, cgit's `/commit/?id=<hash>`), the host against a
  list, and the hash must be hex; from these bodnuti builds the clone
  URL. Nothing else from the mail or the model reaches git.
- `git fetch --filter=blob:none` of that repository into a cache in
  the work directory, in the step that already has the network for b4,
  not in the check container. A repository over a size limit (the
  kernel) gets only the commit's `.patch` and no branch or tag answer.
- From the fetch: whether the commit exists, the branches and tags that
  contain it (`git branch -r --contains`, `git tag --contains`),
  whether the carried hunks are the commit's (`git patch-id` of both),
  and the trailers upstream's message has that the carried one lacks
  (`Signed-off-by:`, `Link:`, `Reviewed-by:`).

What a fixed rule can say from that is a check (§0): a Backport to a
commit that does not exist. Missing upstream trailers and the branches
and tags go to the model with the diff, as facts; they become a rule
only once maintainers confirm one. Only a
patch whose hunks differ goes to the model: layer 4 gets both diffs as
a tool's output and says whether the difference is an adaptation the
header names (libjitterentropy's 3.7.0 rework) or code upstream does
not have.

The plugin's skill says the same for Claude: fetch the commit, and ask
which tags contain it.

Measured on the replay's two class 5 cases, then on every backport of
a month of the lists, counting fetch failures and time per patch.

Built on 30 November 2026 (`upstream::commit`), smaller than the above:
no fetch of the repository, so no branches or tags yet. bodnuti
downloads the commit's `.patch` (GitHub, GitLab, cgit; a full hash
only; a host the layer fetches from), compares `git patch-id` with the
carried patch, and gives upstream's diff of the files the backport
changes, the files it leaves out, and upstream's trailers it lacks.
With `upstream_commit` among the check pass's tools this goes into the
request of every patch that carries a Backport, and the check pass can
call it as a tool. On libjitterentropy 3.7.0 it reports that the
hunks differ and that upstream also changed two files the backport
leaves out.
Of the 271 Backport lines added to OE-Core and meta-openembedded since
September 2026, 235 fetch (median 0.3 s); 14 give no URL, 18 a pull
request, an issue or another form that names no commit, and 4 fail on
savannah and infraroot.

### 7.4 The releases that contain a backport (built)

For the commit a Backport names, bodnuti fetches the upstream
repository's history as commits only (`--filter=tree:0`, no trees or
files) into a cache beside the clone, and says which release tags
contain it, or that none does and which branches do. A Backport of a
commit no release contains should say Accepted. On libjitterentropy
3.7.0's carried patch: no release tag contains it, only master. It is
a fact in the request for now; since a fixed rule can decide it, it
should become a check once checks can reach the network outside the
container (open).

### 7.5 A submission that was merged (built)

For a carried patch whose `Upstream-Status: Submitted [URL]` names a
GitHub pull request or a GitLab merge request, bodnuti asks the host's
API whether it was merged and as which commit; then the status could be
Backport with that commit. The URL may point anywhere, so bodnuti also
fetches the request's diff and compares it with the carried hunks, as
for a Backport: the same patch-id, or the request's diff of the files
the patch changes and the files it leaves out. GitHub's API without a token allows 60
requests an hour, enough for the few Submitted patches a day. A fact
for now; a check once checks reach the network (§7.4).

### 7.3 What an upgrade changes upstream (built)

For a version upgrade, a recipe renamed to a new version, bodnuti
fetches upstream's source of both versions (as §7.1, from a host the
layer already uses) and gives the model the diff of the build files
between them: meson_options.txt and meson.options, configure.ac,
CMakeLists.txt, pyproject.toml, setup.py and Cargo.toml, in every
directory. The model judges whether the recipe follows: a new option
left on auto-detection, a new dependency it lacks, an option it sets
that is gone. On x265 4.2 to 4.3 it shows new architectures and a new
ARM64 option in source/CMakeLists.txt; on brotli 1.2.0 to 1.2.1 the
build files did not change and nothing is added.

### 7.1 Upstream source for the recipe (built)

The check pass's votes on orc's hotdoc knob refuted a true finding by
asserting that upstream has no meson option for it; nothing in the
request could show either way. Class 4 (code in the upstream project)
needs the same source.

Listed in a config's `tools` (not by default, as they reach the
network; each tool can be listed or left out), two more read-only
tools, `upstream_grep` and `upstream_show`, take a
recipe of the tree after the patch and read its upstream source at
the recipe's version. bodnuti, not the model, gets that source, from
the recipe, which is untrusted like the mail:

- The first `SRC_URI` entry, with `${PV}`, `${BPN}`, `${PN}` and
  `${BP}` from the file name and nothing else expanded: a tarball over
  http or https with `SRC_URI[sha256sum]`, or git with a 40-digit
  `SRCREV`. Anything else has no upstream source.
- The host must already appear in a `SRC_URI` of the layer before the
  patch, so a patch cannot point bodnuti at a new host; no IP literals.
- A tarball is fetched with curl (http and https only, at most 200 MB,
  five minutes), checked against the sha256, unpacked by tar into a
  temporary directory and stored as a git tree in the clone under
  `refs/bodnuti/upstream/`; git stores symlinks as text, so no tool
  follows one. A git source is fetched by its commit, `--depth 1`.
- The tools then read that tree as `grep` and `show` read the patched
  one: fixed strings, the same caps.

### 7.2 Tools by layer (draft)

A rule for which layer may use what, by cost and risk:

| Layer | Tools |
|---|---|
| 3, the review | none: the request alone |
| The check pass | read-only and local: `grep`, `show`, `log` on the patched tree |
| 4, escalation | everything that costs time or reaches the network: the upstream source (§7.1), the upstream commit of a backport (§7), later heavier checks such as pyflakes on the patched upstream source |

Network access and code from elsewhere then happen in one layer and for
few patches. The check pass still needs upstream at times: on orc its
votes split over whether upstream has a meson option, which only the
upstream source settles, and orc's patch touches no class, so today's
rules would not escalate it.

So a check pass that cannot settle a finding locally escalates the
patch instead of refuting the finding: when its votes split, or when a
vote refutes or confirms on a claim about upstream or about something
missing that no tool output in the conversation shows. Layer 4 then
judges that finding with all tools; its verdict replaces the check
pass's. Layer 4 stays the only layer with the network.

To build after the current measurements; measured on the judge set and
the logic set, counting escalations and time.

## 8. Smaller requests

A request is mostly context, not patch. The kernel SPDX patch of the
replay (core9) sends 73 KB, about 18,000 tokens:

| Part | Bytes |
|---|---:|
| System prompt: instructions and classes | 4,700 |
| Guides (review core, false positives, severity, two patterns) | 10,100 |
| The patch | 4,200 |
| Two touched files, whole up to 12 KiB each | 24,600 |
| Six `git grep` results | 24,100 |
| Docs | 2,600 |

On the workstation gpt-oss-20b took 84 seconds a request on average
over the 8 logic patches, and the review 33 of the run's 69 minutes;
the check pass sends the same context again for every finding and
turn. A smaller request is faster locally and cheaper hosted, and
leaves a reasoning model more of its context.

- Files as windows (built): a file over 12 KiB goes as 60 lines on each
  side of each hunk, with the line numbers left out marked, instead of
  its first 12 KiB. For kernel.bbclass, changed at line 860, the first
  12 KiB held none of the change, and gpt-oss reported `deploydir` as
  never defined in a function it could not see.
- No `git grep` for a local variable of a Python function or for
  BitBake's own names (built): of the six searches here, `inherits` and
  `build_objset` are locals of the function the patch changes and
  `__anonymous` is every recipe's anonymous function, 18 KB together.
  The other three find the helpers the patch calls, which a call with
  the wrong arguments (class 4) needs.
- The severity guide goes to the check pass only: layer 3 needs the
  scale's words, which the schema gives.

Together the two shrink the requests of 7 logic patches from 344 to
282 KB, the kernel SPDX patch's from 73 to 43 KB. Measured on the 8
logic patches and the 13 patches of the clean retest: no defect found today may be lost, and the time per patch and
the tokens are reported next to it. The Claude plugin is unaffected:
Claude reads what it needs.

## 10. Final values from BitBake (draft)

Many false findings guessed a value BitBake computes: x265's `S`, a
PACKAGECONFIG that is empty or not, what HOST_CC_ARCH is in a native
build, whether a variable reaches a task. The model reads assignments
and has to expand them in its head; BitBake can say.

What layer 2 adds, in the check container, with no model and no
network:

- For each recipe the patch touches, parsed before and after the patch,
  for the target and for each BBCLASSEXTEND variant (native,
  nativesdk): the final value of every variable the diff assigns or
  reads (`changed_names()`), and of PACKAGECONFIG, DEPENDS, PACKAGES,
  S and LICENSE. For a class or an include, the same for up to three
  recipes that inherit or require it, found with `git grep`.
- One context item, "bitbake", with each value that differs between
  before and after or between variants, and the others once. Cut like
  every item, and marked untrusted: the values come from the patch.
- A recipe that no longer parses is a layer 1 finding of its own,
  `bodnuti.bitbake.parse`, with BitBake's first error line: a check,
  not a model's guess.

How: BitBake's tinfoil, configuration only (`prepare(config_only=True)`)
and then `parse_recipe_file()` per recipe, so no other recipe is
parsed. A build directory in the container's tmpfs; bblayers holds
OE-Core's meta, the patched layer and the layers it depends on
(LAYERDEPENDS, from the cache); local.conf sets MACHINE = "qemux86-64",
BB_NO_NETWORK = "1" and removes sanity. "After" is the worktree the
check already applied the series in (`workspace.rs`); "before" is a
second worktree at the base. The BitBake clone is mounted read-only at
/bitbake, as OE-Core is at /oecore. Measured on the host with OE-Core
762c4cfa7c and BitBake 0861e6e5b: 1.1 to 1.4 s for the configuration,
0.1 s a recipe, the target and native variant of zlib included.

Security: parsing runs the patch's Python (anonymous functions,
`${@...}`), where today nothing from a patch runs. It runs where the
checks already run: `--network none`, no secret mounted (the review key
stays with the watcher, outside the container), every other mount
read-only, as a non-root user, with a timeout of 120 s, and memory and
process limits on the container. Its output goes only into the request,
as untrusted text like the mail.

Not in scope: building (the AutoBuilder builds what is staged, §6.1),
other machines or distros, a whole-world parse, and layers from other
repositories: only OE-Core and the patched repository's layers that the
recipe's layer depends on are configured, so a layer that needs another
repository gets no values instead of values from a guessed setup.
OE-Core and BitBake are taken as they were when the patch was written,
on the branch its subject names (`[scarthgap]`): OE-Core's branch, and
the BitBake release its sanity.conf asks for.

Built on 30 November 2026: `src/bitbake.rs` and
`assets/bitbake_values.py`, on with `BODNUTI_BITBAKE`; on orc's patch the
values took 7 s of a 28 s check, most of it two worktrees of OE-Core.

### 10.1 A combination left out (built)

Class 3 of §0.1, "vulkan without x11 or wayland fails to build", is a
question of DISTRO_FEATURES. bodnuti reads which features a touched
recipe tests for (`bb.utils.contains`, `filter`, REQUIRED_, ANY_OF_ and
CONFLICT_DISTRO_FEATURES; at most six) and parses it again without each,
without each pair and without all, dropping backfilled features through
DISTRO_FEATURES_BACKFILL_CONSIDERED. Each variant shows only the words
its values lose or gain against the target, or that BitBake skips it.
On gstreamer1.0-plugins-bad's ANY_OF_DISTRO_FEATURES patch: without x11
and wayland, PACKAGECONFIG keeps vulkan and the recipe is not skipped.
About 3.7k characters and 7 s more for that recipe.

The AutoBuilder joins later in two places: a failure bodnuti pins on a
series confirms a model finding in that recipe (`outcomes.rs`, §6.1),
and starts layer 4 for the series with the failing lines of the build
log, so the review can point the author at the line that broke.

Measured on the judge set and the replays: the false findings that
guessed a value (x265's `S`, the kernel's `deploydir`) must be refuted
or not raised, clang and orc must stay, and the time a patch must not
grow by more than a few seconds.

## 11. Patches the model need not see (built)

Model time is the cost: about 20 minutes a patch on one GPU. A patch
whose every change a check covers goes to the checks only, with "model
review skipped" and the reason on its page:

- it only drops carried patches: their files and their SRC_URI
  entries. A removed DEPENDS or line of code can break others, so it
  stays reviewed;
- it only bumps a version: SRCREV, SRC_URI checksums and PV in the
  recipe, and dropped carried patches, and upstream's build files did
  not change between the two versions (§7.3). A changed
  LIC_FILES_CHKSUM, a new or refreshed carried patch, or a changed
  build file keeps the review.

Of the 303 patches queued on the live preview on 30 November, 2 only
drop carried patches and 67 change only versions, so up to a fifth
less model time, as far as upstream's build files are unchanged.

## 12. Checks that need the network (built)

Some questions a fixed rule decides need the network: whether the commit
a Backport names is in an upstream release (§7.4), whether a Submitted
pull request was merged (§7.5), whether the carried hunks are the
commit's. Today they reach the model as facts, because the checks run
in the container without network, and the model should not judge what
a rule decides.

Proposal: a step on the host, after the container check and before the
report is saved, `upstream::checks(report, clone)`. It reuses the code
of §7 and adds findings like any check, with `tool: Bodnuti`, so they
count, show on the page and are compared base against head like the
others:

- `bodnuti.upstream.submission-merged`: the pull or merge request was
  merged; Backport with its commit.
- `bodnuti.upstream.backport-differs`: the carried hunks are not the
  commit's and the header names no adaptation (`Backport [... ] with
  changes`, "backported"): a warning, as maintainers do ask for the
  difference to be explained.

Limits and safety, as §7: only hosts the layer already fetches from,
only GitHub, GitLab and cgit URL forms, fetches with timeouts and size
limits, results cached in the clone. A host that does not answer is a
tool error, not a finding. `bodnuti check` on a laptop runs the step
too, with the network the user's machine has; `--offline` skips it.
The model's request keeps the facts only where a rule cannot decide
(hunks that differ with a reason given).

Decided on 30 November 2026: on the host. Built is
`submission-merged`; `backport-differs` waits,
as an adapted backport is common and its reason is often only in
prose. A host the layer never fetched from is not asked and gives no
error. A `backport-unreleased` check, for a commit no release tag
contains, was built and removed on 1 December 2026: OE-Core has no
`Accepted` status (insane.bbclass and patchtest refuse it), and the
style guide defines Backport as "accepted upstream and included in the
next release", so an unreleased upstream commit is a Backport. It fired
on webkitgtk's fix from the 2.42 branch after 2.42.5.

## 9. Questions

1. Are classes 1 to 4 the right questions, or should the message
   against the diff (class 1) be split from the rest?
2. Should the check of §2 go to patchtest upstream as well?
3. Does a hosted model still need three samples, or is one enough with
   the questions of §1? Measure before choosing the watcher's setting.
4. Can a question run on a smaller model than layer 3? It asks a
   narrower question, so it may be enough, and it would make a laptop's
   integrated GPU keep up: gpt-oss-20b ran about seven times slower
   there than on the 16 GB card. Speed follows the parameters active per token, so
   gpt-oss-20b (3.6B active) is already among the fast ones. This needs
   a model per question in `[review]`; measure it against one model for
   everything.
5. Which status does a backport of a commit in no release take? The
   libgpiod maintainer asked for `Accepted` in 2026, but the recipe
   style guide says `Backport` covers a commit "included in the next
   release", and `Accepted` was replaced by `Backport` in 3.2. bodnuti
   follows the guide unless OE maintainers say otherwise.

### 12.1 Code that rides under an upstream link (built)

A carried patch that names a real upstream commit but carries one more
hunk looks clean to a reviewer who follows the link, and a version
upgrade can set SRCREV to any commit while its file name claims a
release. Both are supply-chain risks no BitBake check covers: the
fetcher checks a tarball's sha256, which the same patch sets, and a git
SRCREV against `tag=` only when the recipe has one.

- `bodnuti.upstream.backport-differs`: the changed lines of the carried
  patch that the commit its `Backport [URL]` names does not change,
  whitespace collapsed, context and line numbers ignored.
- `bodnuti.upstream.srcrev-tag`: for a recipe whose SRCREV the patch
  sets, with a release version in its file name and no `tag=`, upstream
  has a tag for that version and SRCREV is not its commit.

Both are notes, shown with the style notes and not counted. Measured on
2 December 2026: of 120 merged OE-Core backports from GitHub, 17 differ
from their upstream commit, mostly conflicts resolved on an older tree
(Makefile.am test lists, vendored paths), none with a word in the header
that says so; of the few git recipes with a release version and no
`tag=`, mesa-demos 9.0.0 and others already in the tree use a SRCREV
that is not the tag's. Counted, either would flag accepted practice.
They run with the other network checks (§12), on hosts the layer
already fetches from.


### 12.2 Carried patches that no longer apply (proposed)

pseudo 1.99.2 (November 2026) moved SRCREV past a commit that already
holds the change of a carried patch, `0001-makewrappers-...`; do_patch
failed on the AutoBuilder a day later. The local model found it from the
commit message's changelog; Claude with the plugin's rules, reading the
same mail, did not. A fixed rule decides it, so it belongs in the checks
(§0), not in the model's request.

Proposal: for a version upgrade (the recipe renamed, or SRCREV or the
tarball's sha256 changed), bodnuti already stores the new upstream tree
(§7.1, `upstream::tree`). For each `file://*.patch` or `.diff` in the
recipe's SRC_URI after the patch, with its `;striplevel=` and
`;patchdir=`, run `git apply --check` of the carried patch against that
tree, from an index built from it, never touching a work tree:

- applies: nothing;
- does not apply, and `git apply --check -R` does: the change is
  upstream already; `bodnuti.upstream.patch-upstreamed`, an error, "drop
  it from SRC_URI and the layer";
- applies neither way: `bodnuti.upstream.patch-fails`, an error, "do_patch
  will fail; refresh it".

Counted, as a failing do_patch is a build failure. Limits: quilt and
`git apply` differ on fuzz (BitBake's patch tool allows none since
2023, so no more false than a build); a patch applied only under an
override (`:append:class-native`) is checked like the others but named
with that condition; recipes whose upstream source bodnuti cannot fetch
(§7.1 hosts, variables it does not expand) are skipped as a tool error.
To measure before building: the 2026 OE-Core upgrades whose v1 a
maintainer or the AutoBuilder rejected for a failing patch, and 150
merged upgrades for false findings.

Question: run it on the host with the other network checks (§12), or
give the container the upstream trees bodnuti already stored?
