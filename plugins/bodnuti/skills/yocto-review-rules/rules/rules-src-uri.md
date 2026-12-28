<!-- select: .bb .bbappend .inc SRC_URI -->
# Rules: SRC_URI

Applies to: `.bb`, `.bbappend`, `.inc` hunks that change `SRC_URI`,
`PYPI_SRC_URI`, `S`, or add a patch to `SRC_URI` behind a condition.

Patch headers (`Upstream-Status`, `CVE:`) are in `patterns/patch-files.md`;
`SRCREV` in `rules-versions.md`.

### SRC-3 Do not apply patches conditionally

- **Severity:** warning
- **Trigger:** a patch added to `SRC_URI` only under an override or
  condition: `SRC_URI:append:libc-musl = " file://x.patch"`,
  `${@bb.utils.contains('DISTRO_FEATURES'|'PACKAGECONFIG', ..., 'file://x.patch', ...)}`.
- **Problem:** the source differs between configurations, the patch rots
  untested in the others, and upgrades break in ways nobody sees.
- **Fix:** make the patch correct for every configuration and apply it
  always; or turn the behaviour into a real build option (and send it
  upstream).
- **Do not report when:** the patch cannot be made configuration
  independent and the commit message says why. Maintainers have accepted
  test-only fixes scoped to one backend (one 2023 reviewer asked for that).
- **Evidence:**
  - "Conditionally applying patches is rarely a good move. Why not always
    apply this?" (bootchart2: switch to add patch from change source in
    do_install, 2019-09)
  - "Conditional patches are terrible for maintainability. Please make it a
    proper meson option, and submit upstream." (systemd: make predictable
    name mac policy opt-out, 2024-04)
