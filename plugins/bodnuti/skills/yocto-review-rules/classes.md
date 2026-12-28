1. The commit message promises what the diff does not do.
2. The change breaks something that uses it: a bbappend or append of the function, a native or nativesdk build, another machine or recipe.
3. A combination left out: a feature, PACKAGECONFIG or DISTRO_FEATURES case that now fails to build or behaves differently.
4. Code in a carried patch or a test that cannot work: a name used but not imported, a call with the wrong arguments.
5. A backport that differs from what its header says it is.
