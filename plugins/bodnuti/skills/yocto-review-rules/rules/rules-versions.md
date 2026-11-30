<!-- select: .bb .bbappend .inc SRCREV PV PE -->
# Rules: SRCREV, PV and Upgrades

Applies to: `.bb`, `.inc` hunks that change `SRCREV`, `PV`, `PE`, the version
in a recipe file name, a `git://` `SRC_URI`, or that come from
`devtool upgrade` / AUH (subject `upgrade X -> Y`).
