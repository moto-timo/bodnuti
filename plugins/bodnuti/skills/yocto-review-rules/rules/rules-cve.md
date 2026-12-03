<!-- select: .bb .bbappend .inc CVE_ -->
# Rules: CVE Metadata in Recipes

Applies to: `.bb`, `.bbappend`, `.inc` hunks that set `CVE_STATUS`,
`CVE_CHECK_IGNORE`, `CVE_CHECK_WHITELIST`, `CVE_PRODUCT` or `CVE_VERSION`.

`CVE:` tags in patch files are in `patterns/patch-files.md`; marking a real,
unfixed CVE as not affecting the recipe is Critical (`severity.md`).

### CVE-2 CVE_PRODUCT and CVE_VERSION must match NVD and follow PV

- **Severity:** warning (CVE checks silently miss or mismatch the recipe)
- **Trigger:** a `CVE_PRODUCT` vendor or product name that is not one NVD
  uses; a literal `CVE_VERSION = "..."` that duplicates information in
  `PV`.
- **Problem:** an invented vendor never matches NVD entries; a literal
  version goes stale on the next upgrade.
- **Fix:** use the vendor:product pair NVD already uses; derive
  `CVE_VERSION` from `PV` (directly or with a small helper).
- **Do not report when:** the vendor name is shown to exist in NVD; the
  literal is needed because the upstream version scheme differs and the
  patch explains it.
- **Evidence:**
  - "Please don't make up vendor names." (builder: set CVE_PRODUCT,
    2024-11)
  - "This will almost certainly become mismatched with PV on version
    updates, so please set from PV with a helper function." (ovmf: set
    CVE_PRODUCT and CVE_VERSION, 2024-03)
