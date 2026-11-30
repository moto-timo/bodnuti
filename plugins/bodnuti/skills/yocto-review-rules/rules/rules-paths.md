<!-- select: .bb .bbappend .inc .bbclass /usr /etc /lib /bin STAGING -->
# Rules: Paths in Recipes

Applies to: `.bb`, `.bbappend`, `.inc` hunks with `do_install`, `FILES`,
`EXTRA_OE*`, `export`, `*FLAGS`, or `sed`/`install`/`mv`/`ln` commands that
contain a literal `/usr`, `/etc`, `/var`, `/lib`, `/bin`, `/sbin`, or refer
to `${D}`, `${WORKDIR}`, `STAGING_*` or `*_native` variables.

### PATH-2 Point the build at the sysroot, not at ${D} or native paths

- **Severity:** warning
- **Trigger:** an option or export that tells the build where a dependency's
  headers or libraries are, written as `${RECIPE_SYSROOT}/usr`,
  `${STAGING_DIR_TARGET}/usr`, `${D}/...`, or, in a target recipe,
  `${libdir_native}` and other `*_native` variables.
- **Problem:** `/usr` is hard-coded; `${D}` is this recipe's own install
  tree, empty at compile time; `*_native` variables point at the build
  host's layout, not the target's.
- **Fix:** `${STAGING_EXECPREFIXDIR}`, `${STAGING_INCDIR}`,
  `${STAGING_LIBDIR}`, `${STAGING_DIR_TARGET}${prefix}`; or `inherit
  pkgconfig` and let the build find the dependency itself.
- **Do not report when:** `${D}` is used as the install destination
  (`DESTDIR=${D}` in `do_install`); the recipe is a native recipe using
  `*_native` variables.
- **Evidence:**
  - "Hardcoding /usr may not be best here. Can you figure out a bitbake
    variable to use here ?" (iperf3: Upgrade to 3.6, 2018-07)
  - "perhaps use STAGING_EXECPREFIXDIR" (libnet-ssleay-perl: Fix configure
    issue, 2018-08)
  - "Why libdir_native (_native suffix also in other variables) when this is
    target recipe?" (netdata: add new recipe, 2016-04)
