<!-- select: .bb .bbappend .inc .bbclass DEPENDS inherit -->
# Rules: Build and Runtime Dependencies

Applies to: `.bb`, `.bbappend`, `.inc` hunks that change `DEPENDS`,
`RDEPENDS`, `RRECOMMENDS` or `inherit`, especially with `pkgconfig`,
`python*`, `gettext`, `cmake`, `glibc*`, `libtirpc`, `libxcrypt` or `bash`.

General rules (native vs target, shlibs, `PACKAGECONFIG` for optional
dependencies) are in `patterns/packaging.md`.

### DEP-3 Do not hard-code glibc; use the virtual provider

- **Severity:** error (musl builds fail)
- **Trigger:** `RDEPENDS`/`DEPENDS` naming `glibc`, `glibc-dev`,
  `glibc-utils`, `glibc-gconv-*` or `locale-base-*` without a
  `:libc-glibc` override; a direct dependency on `libtirpc` or `libxcrypt`
  where a virtual exists.
- **Problem:** those packages do not exist with musl, so the dependency
  fails there.
- **Fix:** put glibc-only runtime dependencies under
  `RDEPENDS:${PN}:append:libc-glibc = " ..."`; depend on `virtual/librpc`,
  `virtual/crypt`, `virtual/libiconv`; for an on-target toolchain use
  `packagegroup-core-standalone-sdk-target` rather than picking parts.
- **Do not report when:** the recipe is glibc-only (`COMPATIBLE_HOST` or a
  libc override excludes musl), or the line already carries a libc override.
- **Evidence:**
  - "Using glibc here breaks musl builds." (coreutils: add ptest, 2019-11)
  - "you perhaps want virtual/crypt instead of libxcrypt, secondly it fails
    to build with musl" (minifi: Add recipe for c++ version, 2020-08)
  - "the dependency has a `PROVIDES = "virtual/librpc"`, so I think
    depending on virtual/librpc should be the safest way" (ltp: fix rpc
    build error, 2020-12)
