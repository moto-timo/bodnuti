# Checks and tests

Every check bodnuti runs on a layer series, what it reports, whether it
counts against the series, and the test that keeps it honest. A finding
counts only when it is new: each checker runs on the tree before and after
the series, and only what the series adds is reported. Style notes are
shown on request and never counted.

The rule behind the list: what a fixed rule can decide cheaply is a check;
the model only judges what needs the code understood
(`designs/PHASE4.md` §0, §2).

## Checkers bodnuti drives

| Checker | What | Counted | Where |
|---|---|---|---|
| patchtest | commit message, shortlog, Signed-off-by, and the `Upstream-Status`, `Signed-off-by` and `CVE:` headers of added `.patch` files | yes | `src/patchtest.rs` |
| oelint-adv | its recipe, class, include and configuration rules | yes, except the style ids in `src/oelint.rs` `STYLE`; `homepageping` and `bbclass.underscores` are suppressed; `vars.multilineindent` is patched to skip a value it would crash on | `src/oelint.rs` |
| shellcheck | shell in task functions and shipped scripts, as `/bin/sh` | yes | `src/shell.rs` |
| ruff | in a layer's Python (meta/lib/oe, oeqa, scripts): syntax errors, undefined names, comparisons always true or false (`E9,F63,F7,F82`) | yes | `src/ruff.rs`, `ruff::tests::a_layer_is_checked_for_bugs_only` |

## bodnuti's own oelint-adv rules

In `assets/oelint/bodnuti_rules/rules.py`, built into the binary and passed
with `--customrules`. Each was tried on 150 merged OE-Core recipes before it
was added; what fired on accepted practice was left out or made a style
note. Test: `oelint::tests::the_custom_rules_find_what_maintainers_ask_for`,
which runs the real oelint-adv on recipes that trigger each rule (skipped
when oelint-adv is not installed).

| Id | Reports | Severity |
|---|---|---|
| `bodnuti.pv` | `PV` contradicts the version in the recipe's file name (python3-construct_2.10.70.bb with `PV = "1.0+git"`) | warning |
| `bodnuti.pv-redundant` | `PV` repeats the version the file name sets | warning |
| `bodnuti.cve-tag` | a carried patch named for a CVE whose `CVE:` tag names another (libinput, 2025 for 2026) | warning |
| `bodnuti.backport-hash` | a `Backport` URL with a commit hash of 13 to 39 digits: cut off (curl) | warning |
| `bodnuti.features-check` | `REQUIRED_`, `ANY_OF_` or `CONFLICT_DISTRO_FEATURES` (or `_MACHINE_`) without `inherit features_check` | warning |
| `bodnuti.github-archive` | `SRC_URI` fetches a GitHub `/archive/` tarball | warning |
| `bodnuti.license-spdx` | an old license name (`GPLv2`, `BSD`, `Apache-2`) instead of an SPDX identifier | warning |
| `bodnuti.python2` | `inherit pythonnative`, or `python`/`python-native` in (R)DEPENDS | error |
| `bodnuti.overridable-defaults` | `PACKAGECONFIG` set with `=`, `+=` or `:append` in a recipe, where a distro cannot override it | warning |
| `bodnuti.tool-depends` | a build tool a class brings in DEPENDS (pkgconfig, cmake-native, python3-native, target gettext or python3-setuptools) | warning |
| `bodnuti.bash-rdepends` | `bash` in `RDEPENDS:${PN}` | warning |
| `bodnuti.devtool-leftovers` | the `Committing-changes-from-do_patch` patch or the License-Update example comment of `devtool upgrade` | warning |
| `bodnuti.sysroot-paths` | `${RECIPE_SYSROOT}/usr`, `${STAGING_DIR_*}/usr` or `${D}` in `EXTRA_OECONF`, `_OECMAKE`, `_OEMESON` | warning |
| `bodnuti.glibc` | `glibc`, `glibc-dev`, `glibc-utils` or `glibc-gconv-*` in a dependency without a `:libc-*` override | error |
| `bodnuti.systemd-units` | `do_install` installs a unit file in a recipe that does not inherit systemd | warning |
| `bodnuti.cve-version` | `CVE_VERSION` repeats the version | warning |
| `bodnuti.pending-submitted` | a carried patch says `Pending` but its header links a pull request, merge request or lore post | warning |
| `bodnuti.packageconfig-fields` | a `PACKAGECONFIG[x]` with the same option in both arms, or more than six fields | error |
| `bodnuti.backport-source` | a `Backport` whose URL is a distribution's (Debian, Fedora, SUSE...), or that names no commit or version at all | warning |
| `bodnuti.srcuri-duplicate` | `SRC_URI` naming an entry twice, or giving a parameter twice | warning |
| `bodnuti.srcuri-missing-file` | a `file://` in `SRC_URI` with no such file in FILESPATH's directories beside the recipe | error |
| `bodnuti.native-paths` | a `*_native` path variable in `EXTRA_OE*` of a target recipe | warning |
| `bodnuti.git-tag` | a git URI in a release recipe without `tag=` | style |
| `bodnuti.packageconfig-auto` | a `PACKAGECONFIG` flag with an empty enable or disable side (orc's hotdoc) | style |
| `bodnuti.conditional-patch` | a carried patch applied only under an override or condition | style |
| `bodnuti.sed-build-files` | `sed -i` on configure, Makefiles, CMakeLists.txt or meson.build | style |
| `bodnuti.strip-reason` | `INHIBIT_PACKAGE_STRIP`, `_DEBUG_SPLIT` or `INHIBIT_SYSROOT_STRIP` set without a comment above it | style |

## bodnuti's checks in Rust

| Id | Reports | Test |
|---|---|---|
| `bodnuti.apply` | the series does not apply to the branch it targets | `publish::tests::an_apply_failure_of_a_landed_patch_is_not_a_finding` |
| `bodnuti.metadata.line-length` | an added line over 200 characters, as patchtest | `metadata::tests::reports_the_long_line_patchtest_failed`, `a_wrapped_line_is_fine` |
| `bodnuti.metadata.license-update` | a changed `LIC_FILES_CHKSUM` without `License-Update:` in the commit | `reports_the_license_change_patchtest_failed`, `a_license_update_tag_explains_the_change`, `a_changed_checksum_on_a_continuation_line_counts`, `a_new_recipe_or_a_moved_value_is_not_a_change` |
| `bodnuti.metadata.cve-check-ignore` | an added `CVE_CHECK_IGNORE` after kirkstone | `reports_added_cve_check_ignore`, `kirkstone_and_dunfell_still_use_cve_check_ignore` |
| `bodnuti.metadata.version-lowered` | a recipe renamed to a version that sorts lower (as dpkg compares) with no `PE` in the change; reverts excepted | `metadata::tests::a_lowered_version_without_pe_is_reported`, `versions_compare_as_dpkg_does` |
| `bodnuti.metadata.placeholder-identity` | a `From:` or `Signed-off-by:` in a carried patch with a placeholder identity (`@example.com`, `root@localhost`, OE Builder) | `metadata::tests::a_carried_patch_names_people` |
| `bodnuti.srcuri.leftover-file` | a patch file dropped from `SRC_URI` but left in the layer | `srcuri::tests::*` |
| `bodnuti.bitbake.parse` | with `BODNUTI_BITBAKE`, a recipe that no longer parses after the patch | `bitbake::tests::a_changed_value_shows_what_it_was` (the rendered error) |

## Checks that need the network

Run on the host after the container check, in the watcher and in
`bodnuti check`; `--offline` skips them. Only hosts the layer already
fetches from are asked; one that is not answering is a tool error, not a
finding (`designs/PHASE4.md` §12). Tests:
`upstream::tests::the_releases_that_contain_a_commit`,
`network_checks_read_the_status_and_stay_with_known_hosts`,
`a_submission_url_and_its_merge`,
`a_backport_with_a_line_upstream_lacks_is_told_apart`,
`tags_for_a_version_are_peeled_and_exact`.

| Id | Reports | Severity |
|---|---|---|
| `bodnuti.upstream.backport-differs` | note, not counted: the changed lines of a `Backport` that its upstream commit does not change (§12.1) | info |
| `bodnuti.upstream.srcrev-tag` | note, not counted: an upgraded git recipe without `tag=` whose SRCREV is not the commit of upstream's tag for its version (§12.1) | info |
| `bodnuti.upstream.submission-merged` | a `Submitted` pull or merge request upstream has merged: `Backport` of its commit | warning |

When a check is added or changes what it reports, raise `report::CHECKS`:
the watcher then checks every series with an older report again, twelve a
list and run (`runner::tests::a_report_from_older_checks_is_told_apart`).
An open series is checked and reviewed as before; a landed one, against
the branch before its first patch landed, with the checks only; a failed
one gets one more try.

## What the model gets, and when it is skipped

Not checks: facts bodnuti gathers deterministically and puts into the model
review's request, so the model judges meaning instead of guessing.

| Fact | Where | Test |
|---|---|---|
| BitBake's final values of the variables a patch touches, before and after, for target and native variants and without each distro feature the recipe tests for | `src/bitbake.rs`, `assets/bitbake_values.py` | `bitbake::tests::*` |
| the upstream commit a `Backport` names, compared hunk for hunk, its trailers and the releases that contain it | `src/upstream.rs` `commit` | `a_carried_patch_compared_with_another_diff`, `backport_urls_become_patch_urls`, `trailers_stop_at_the_diff` |
| a `Submitted` request's code compared with the carried hunks, and whether it was merged | `src/upstream.rs` `submitted` | `a_submission_url_and_its_merge` |
| what an upgrade changes in upstream's build files | `src/upstream.rs` `add_build_diff` | `an_upgrade_pairs_the_old_recipe_with_the_new`, `the_build_diff_shows_only_build_files` |

A patch skips the model when a check covers every change: it only drops
carried patches, or it only bumps SRCREV, checksums and PV while upstream's
build files stay the same (`review::needs_no_model`,
`only_removals_and_plain_version_bumps_skip_the_model`).

## Running the tests

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`BODNUTI_OELINT` names the oelint-adv to run the custom rules with. Two
tests reach the network and are ignored by default:
`upstream::tests::live_upstream_commit` and `live_build_diff`, run with
`cargo test -- --ignored` and `BODNUTI_LIVE_REPO`, `BODNUTI_LIVE_COMMIT`
(and `BODNUTI_LIVE_PATCH`) naming a clone and a commit.
