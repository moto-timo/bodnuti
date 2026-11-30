<!-- select: .bb .bbappend .inc SRCREV PV PE -->
# Rules: SRCREV, PV and Upgrades

Applies to: `.bb`, `.inc` hunks that change `SRCREV`, `PV`, `PE`, the version
in a recipe file name, a `git://` `SRC_URI`, or that come from
`devtool upgrade` / AUH (subject `upgrade X -> Y`).

### VER-3 A version that sorts lower needs a PE bump

- **Severity:** warning (package feeds stop offering the upgrade)
- **Trigger:** a change where the new `PV` sorts lower than the old one,
  for example from a snapshot-number version (`131`) to a release
  (`1.7.5`), or from a `+git` version above a future release to that
  release.
- **Fix:** increase `PE` (`PE = "1"`), or choose a `PV` that keeps sorting
  upwards.
- **Do not report when:** `PE` is already bumped in the same patch, or the
  new version sorts higher (compare as dpkg/opkg would, digit groups
  numerically).
- **Evidence:**
  - "131 > 1.7.5, so you'll need to add PE="1" to ensure upgrades happen."
    (lz4: upgrade to v1.7.5, 2017-02)
  - "perhaps we should leave room for sorting 2.1.0 higher than whatever we
    do now" (luajit: Upgrade to 2.1.0-beta3, 2020-02)

### VER-4 Remove devtool upgrade leftovers

- **Severity:** warning
- **Trigger:** an upgrade that adds a patch named like
  `0001-Committing-changes-from-do_patch.patch`, or keeps the comment block
  `devtool upgrade` writes above `LIC_FILES_CHKSUM` (ending
  "(example: 'License-Update: copyright years updated.')").
- **Problem:** the patch is an artefact of devtool, not an upstream change;
  the comment is instructions to the author, not recipe content.
- **Fix:** drop the generated patch and the comment; put the license
  explanation in the commit message (a License-Update: line).
- **Do not report when:** a patch with a similar name has real content and a
  proper header.
- **Evidence:**
  - "These two are 'devtool upgrade' noise, and should be removed."
    (libmodule-build-perl: upgrade 0.4229 -> 0.4231, 2020-02)
  - "above cruft should be deleted." (python3-scons{-native}: upgrade
    4.1.0 -> 4.2.0, 2021-08)
