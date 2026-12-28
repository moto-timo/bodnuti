---
name: yocto-review-rules
description: Read this before reviewing, judging or commenting on any Yocto Project, OpenEmbedded or BitBake patch (a mail or diff touching .bb, .bbappend, .inc, .bbclass, .conf, a carried .patch file, meta/lib/oe or oeqa; CVE backports, version upgrades, SRC_URI, LICENSE, PACKAGECONFIG, Upstream-Status headers), and before writing such a change. Holds the rules OE-Core and meta-openembedded maintainers enforce, condensed from ten years of list review, and the BitBake behaviour that looks like a bug but is not, so a review reports real problems and no false ones. Even when the patch looks clean, check it against these rules before saying so.
allowed-tools: Read
---

# Yocto review rules

Each rule was raised by maintainers at least twice, and the author changed
the code because of it. Every rule gives its trigger, what is wrong, the
fix, when **not** to report it, and real quotes with the patch and month.

Facts first: when the bodnuti skill can run, run it with `--facts` and
read what it prints (the upstream commit a Backport names, compared with
the carried hunks; what an upgrade changes in upstream's build files).
They settle what the diff alone cannot.

Read only the files for what the change touches, not all of them:

| Change touches | Read |
|---|---|
| any recipe, class or carried patch, before reporting | `rules/rules-bitbake.md` (BitBake behaviour that is not a defect) |
| any patch, before reporting | `facts.md` (short BitBake and OE-Core facts reviewers often get wrong) |
| `RDEPENDS`, `FILES`, `INSANE_SKIP` assignments | `rules/rules-assignments.md` |
| `PACKAGECONFIG` | `rules/rules-packageconfig.md` |
| `DEPENDS`, `RDEPENDS`, `inherit` | `rules/rules-dependencies.md` |
| `DISTRO_FEATURES`, systemd, polkit, x11 | `rules/rules-distro-features.md` |
| `SRC_URI` | `rules/rules-src-uri.md` |
| `SRCREV`, `PV`, `PE`, a version upgrade | `rules/rules-versions.md` |
| `LICENSE`, `LIC_FILES_CHKSUM` | `rules/rules-licensing.md` |
| `CVE_STATUS`, `CVE_PRODUCT` | `rules/rules-cve.md` |
| `PACKAGES`, package splits, ptest, `INSANE_SKIP` | `rules/rules-packaging.md` |
| compiler flags, `EXTRA_OE*`, `sed` on build files | `rules/rules-build-fixes.md` |
| a `.bbclass` | `rules/rules-classes.md` |
| a carried `.patch` or `.diff` file | `rules/rules-patch-headers.md` |
| Python files in `meta/lib`, `scripts/` (class code: `rules-classes.md`) | `rules/rules-oe-python.md` |
| oe-selftest and other `oeqa` tests | `rules/rules-oeqa.md` |
| `run-ptest`, init scripts, unit files for the target | `rules/rules-target-scripts.md` |

How to use them:

- Report a rule's problem only when its trigger is in the change and none
  of its "do not report when" cases applies. Check the layer first: a
  value may be set in an `.inc`, a class or a `.bbappend`. When you
  search the tree with the shell, run one lookup per command, or end a
  chain of lookups with `; true`: a file or glob that does not exist
  otherwise marks the whole command failed, though its results came.
- They are not style rules. Do not raise taste, wording or formatting
  because a rule is near it.
- They are not the whole list. Still review the change itself: a broken
  hunk, a wrong path, code that cannot work is a finding even when no
  rule names it, if you can show it from the patch.
- Spend the review on what needs the code understood: the five kinds
  of defect in `classes.md`, in that order. bodnuti asks its model for
  the same five. For the fifth, fetch the upstream commit as a patch
  (`<commit URL>.patch` on GitHub or GitLab, `/patch/?id=<hash>` on
  cgit), compare its hunks with the carried ones, and say so if you
  cannot.
- Before reporting that something is not defined, does not exist or
  lives elsewhere, search the layer for it; with the mail only, say
  that you could not check rather than report it.
- Before saying what upstream has or lacks (a build option, a file, a
  function), read the upstream source at the recipe's version, from its
  `SRC_URI` and `SRCREV` or checksum, as bodnuti's upstream tools do.
- Do not report a guess ("likely", "may", "if this takes only ..."):
  show what you suppose from the patch, the layer or upstream, or leave
  it out.
- What a fixed rule could find by reading the patch (a header's form, a
  missing tag, whether a name is listed in a variable) is for the
  checks: run the `bodnuti` skill for it, and do not report it again
  from these rules.
- Some rules say "as of <year>": check the branch. Stable branches keep
  older policy.

The first line of each file, `<!-- select: ... -->`, is how bodnuti picks
the files per patch: file types or `path=` parts the change touches, then
text its changed lines contain. These rules build on sashiko's Yocto
guides and do not repeat them. Draft: condensed with an AI, every quote
checked against the list mail; not yet reviewed by a maintainer.
