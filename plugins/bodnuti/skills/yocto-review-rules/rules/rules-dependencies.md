<!-- select: .bb .bbappend .inc .bbclass DEPENDS inherit -->
# Rules: Build and Runtime Dependencies

Applies to: `.bb`, `.bbappend`, `.inc` hunks that change `DEPENDS`,
`RDEPENDS`, `RRECOMMENDS` or `inherit`, especially with `pkgconfig`,
`python*`, `gettext`, `cmake`, `glibc*`, `libtirpc`, `libxcrypt` or `bash`.

General rules (native vs target, shlibs, `PACKAGECONFIG` for optional
dependencies) are in `patterns/packaging.md`.
