"""bodnuti's own oelint-adv rules (designs/PHASE4.md §2): static checks that
maintainers ask for again and again, loaded with --customrules. Each reads
only the recipe and the patch files its SRC_URI names; no model."""
import os
import re
from typing import List

from oelint_parser.cls_item import Comment, FlagAssignment, Function, Inherit, Variable
from oelint_parser.cls_stash import Stash

from oelint_adv.cls_rule import Classification, Rule

CVE = re.compile(r"CVE-\d{4}-\d{4,}")


def file_version(path: str) -> str:
    """The version a recipe's file name gives, 2.10.70 in foo_2.10.70.bb;
    empty for foo_git.bb or no version."""
    name = os.path.basename(path)
    if not name.endswith(".bb") or "_" not in name:
        return ""
    version = name[:-3].rsplit("_", 1)[1]
    return version if version[:1].isdigit() else ""


def plain_pv(stash: Stash, _file: str) -> list:
    """The PV assignments with = ?= ??= := and no override."""
    items = stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                              attribute=Variable.ATTR_VAR, attributeValue="PV")
    return [i for i in items if not i.SubItem and i.VarOp.strip() in ("=", "?=", "??=", ":=")]


class PvContradictsFileName(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.pv", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="PV contradicts the version in the file name; the package is built with the wrong version")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        version = file_version(_file)
        if not version:
            return []
        number = re.split(r"[^\d.]", version)[0] or version
        res = []
        for i in plain_pv(stash, _file):
            literal = re.sub(r"\$\{[^}]*\}", "", i.VarValueStripped)
            # A literal without a digit, as linux-yocto's "+git", says nothing.
            if re.search(r"\d", literal) and number not in literal:
                res += self.finding(i.Origin, i.InFileLine,
                                    f'PV is set to "{i.VarValueStripped}", but the file name gives version {version}')
        return res


class PvRepeatsFileName(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.pv-redundant", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="PV repeats the version the file name already sets; drop the line")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        version = file_version(_file)
        return [f for i in plain_pv(stash, _file) if version and i.VarValueStripped == version
                for f in self.finding(i.Origin, i.InFileLine)]


class GitUriWithoutTag(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.git-tag", severity="info",
                         run_on=[Classification.RECIPE],
                         message="the git URI has no tag=: name the release tag, such as tag=v${PV}, so the fetcher checks SRCREV against it")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        version = file_version(_file)
        if not version or "git" in version:
            return []
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="SRC_URI"):
            for uri in i.get_items():
                if not uri.startswith(("git://", "gitsm://")):
                    continue
                params = uri.split(";")[1:]
                # name= marks one of several sources, as a kernel's metadata.
                if not any(p.startswith(("tag=", "name=")) for p in params):
                    res += self.finding(i.Origin, i.InFileLine)
        return res


def patches(stash: Stash, _file: str):
    """Each patch file of the recipe, with its text and the SRC_URI item
    that names it."""
    uris = stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                             attribute=Variable.ATTR_VAR, attributeValue="SRC_URI")
    for path in stash.GetFiles(_file, "*.patch") + stash.GetFiles(_file, "*.diff"):
        item = next((u for u in uris if os.path.basename(path) in u.VarValue), None)
        if item is None:
            continue
        try:
            with open(path, encoding="utf-8") as f:
                yield path, f.read(), item
        except (OSError, UnicodeDecodeError):
            continue


class CveTagNamesAnotherCve(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.cve-tag", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="the patch is named for {NAMED}, but its CVE: tag names {TAGGED}; cve-check counts the wrong CVE as fixed")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for path, text, item in patches(stash, _file):
            named = CVE.findall(os.path.basename(path))
            tagged = [c for line in text.splitlines() if line.startswith("CVE:") for c in CVE.findall(line)]
            if named and tagged and not set(named) & set(tagged):
                res += self.finding(item.Origin, item.InFileLine,
                                    self.Msg.replace("{NAMED}", ", ".join(named)).replace("{TAGGED}", ", ".join(tagged)))
        return res


class BackportHashCutOff(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.backport-hash", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="the Backport URL's commit hash in {FILE} has {N} hexadecimal digits, not 40: it looks cut off")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for path, text, item in patches(stash, _file):
            for line in text.splitlines():
                m = re.match(r"\s*Upstream-Status:\s*Backport(.*)", line)
                if not m:
                    continue
                h = re.search(r"(?:/commit/|[?&]id=|;h=|\?h=)([0-9a-fA-F]+)", m.group(1))
                if h and 12 < len(h.group(1)) < 40:
                    res += self.finding(item.Origin, item.InFileLine,
                                        self.Msg.replace("{FILE}", os.path.basename(path)).replace("{N}", str(len(h.group(1)))))
        return res


def inherits(stash: Stash, _file: str) -> set:
    """The classes the recipe, its includes and its appends inherit."""
    out = set()
    for i in stash.GetItemsFor(filename=_file, classifier=Inherit.CLASSIFIER):
        out.update(i.get_items())
    return out


class FeaturesWithoutCheck(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.features-check", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{VAR} is set, but features_check is not inherited, so nothing enforces it")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        if "features_check" in inherits(stash, _file):
            return []
        res = []
        for var in ("REQUIRED_DISTRO_FEATURES", "ANY_OF_DISTRO_FEATURES", "CONFLICT_DISTRO_FEATURES",
                    "REQUIRED_MACHINE_FEATURES", "ANY_OF_MACHINE_FEATURES", "CONFLICT_MACHINE_FEATURES"):
            for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                       attribute=Variable.ATTR_VAR, attributeValue=var):
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{VAR}", var))
        return res


class PackageconfigAutoDetected(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.packageconfig-auto", severity="info",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="PACKAGECONFIG[{FLAG}] has no {SIDE} option, so the build system may detect the feature by itself")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=FlagAssignment.CLASSIFIER):
            if i.VarName != "PACKAGECONFIG" or not i.Flag:
                continue
            flag = i.Flag
            fields = i.Value.strip().strip('"').split(",")
            if len(fields) < 2:
                continue
            for side, value in (("enable", fields[0]), ("disable", fields[1])):
                if not value.strip():
                    res += self.finding(i.Origin, i.InFileLine,
                                        self.Msg.replace("{FLAG}", flag).replace("{SIDE}", side))
        return res


class GithubArchive(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.github-archive", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="SRC_URI fetches a GitHub /archive/ tarball, which GitHub generates and may change; use a release asset or git://")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="SRC_URI"):
            if any(re.match(r"https?://github\.com/[^/]+/[^/]+/archive/", u) for u in i.get_items()):
                res += self.finding(i.Origin, i.InFileLine)
        return res


# Old license names OE-Core no longer accepts, and their SPDX identifiers.
OLD_LICENSES = {
    "GPLv2": "GPL-2.0-only or GPL-2.0-or-later", "GPLv2+": "GPL-2.0-or-later",
    "GPLv3": "GPL-3.0-only or GPL-3.0-or-later", "GPLv3+": "GPL-3.0-or-later",
    "LGPLv2": "LGPL-2.0-only", "LGPLv2+": "LGPL-2.0-or-later",
    "LGPLv2.1": "LGPL-2.1-only or LGPL-2.1-or-later", "LGPLv2.1+": "LGPL-2.1-or-later",
    "LGPLv3": "LGPL-3.0-only", "LGPLv3+": "LGPL-3.0-or-later",
    "BSD": "BSD-2-Clause or BSD-3-Clause", "Apache-2": "Apache-2.0",
    "BSD-0-Clause": "0BSD",
}


class LicenseNotSpdx(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.license-spdx", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="LICENSE names {OLD}, which is no SPDX identifier: use {NEW}")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="LICENSE"):
            for word in re.split(r"[\s&|()]+", i.VarValueStripped):
                if word in OLD_LICENSES:
                    res += self.finding(i.Origin, i.InFileLine,
                                        self.Msg.replace("{OLD}", word).replace("{NEW}", OLD_LICENSES[word]))
        return res


class PythonTwo(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.python2", severity="error",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{WHAT} is Python 2, which OE-Core no longer has: use {NEW}")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Inherit.CLASSIFIER):
            if "pythonnative" in i.get_items():
                res += self.finding(i.Origin, i.InFileLine,
                                    self.Msg.replace("{WHAT}", "inherit pythonnative").replace("{NEW}", "python3native"))
        for var in ("DEPENDS", "RDEPENDS"):
            for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                       attribute=Variable.ATTR_VAR, attributeValue=var):
                for word in i.VarValueStripped.split():
                    if word in ("python", "python-native"):
                        res += self.finding(i.Origin, i.InFileLine,
                                            self.Msg.replace("{WHAT}", word).replace("{NEW}", word.replace("python", "python3")))
        return res


class RecipeDefaultsNotOverridable(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.overridable-defaults", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="{WHAT} in a recipe cannot be overridden from a distro or local.conf: {FIX}")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER):
            # Only the recipe and its includes: classes and configuration
            # are where :remove and :append belong.
            if i.Origin.endswith((".bbappend", ".conf", ".bbclass")):
                continue
            subs = i.SubItems
            per_class = any(s.startswith("class-") for s in subs)
            # VAR:remove is common in merged recipes (18 of 150 sampled),
            # so only the PACKAGECONFIG defaults are checked.
            if i.VarName == "PACKAGECONFIG" and not per_class and (
                    (not subs and i.VarOp.strip() in ("=", "+=", "=+", ".=", "=."))
                    or subs == ["append"] or subs == ["prepend"]):
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace(
                    "{WHAT}", f"PACKAGECONFIG {i.VarOp.strip() if not subs else ':' + subs[0]}").replace(
                    "{FIX}", 'set the defaults with PACKAGECONFIG ??= "..."'))
        return res


class ConditionalPatch(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.conditional-patch", severity="info",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="a patch is applied only under {WHEN}: the source then differs between configurations; apply it always unless the commit says why not")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="SRC_URI"):
            patch = re.search(r"file://\S+\.(patch|diff)\b", i.VarValue)
            if not patch:
                continue
            cond = [s for s in i.SubItems if s not in ("append", "prepend")]
            if cond:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{WHEN}", ":" + ":".join(cond)))
            elif "bb.utils.contains" in i.VarValue or "bb.utils.filter" in i.VarValue:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{WHEN}", "a condition"))
        return res


# Build tools a class brings, and the class to inherit instead.
TOOL_CLASSES = {
    "pkgconfig": "pkgconfig", "pkgconfig-native": "pkgconfig",
    # gettext-native alone is common where the class's gettext is not
    # wanted (5 of 150 merged OE-Core recipes sampled), so only the
    # target gettext.
    "gettext": "gettext",
    "cmake-native": "cmake", "python3-native": "python3native",
    "python3-setuptools": "setuptools3 (python3-setuptools-native)",
}


def is_native(path: str) -> bool:
    return os.path.basename(path).split("_")[0].endswith("-native")


class ToolInDepends(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.tool-depends", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="DEPENDS names {TOOL}, a build tool a class brings: inherit {CLASS} instead")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        if is_native(_file):
            return []
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="DEPENDS"):
            if i.Origin.endswith(".bbclass") or any(s.startswith("class-") for s in i.SubItems):
                continue
            for word in i.VarValueStripped.split():
                if word in TOOL_CLASSES:
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{TOOL}", word).replace("{CLASS}", TOOL_CLASSES[word]))
        return res


class BashForMainPackage(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.bash-rdepends", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="RDEPENDS:${PN} pulls in bash for every image with the package: make the script POSIX sh, or move it to a subpackage")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        return [f for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                             attribute=Variable.ATTR_VAR, attributeValue="RDEPENDS")
                if [s for s in i.SubItems if s not in ("append", "prepend")] == ["${PN}"]
                and "bash" in i.VarValueStripped.split()
                for f in self.finding(i.Origin, i.InFileLine)]


BUILD_FILE = re.compile(r"sed\s+(?:-\w+\s+)*-i\b[^\n;|&]*?(configure\.ac|configure\.in|/configure(?![.\w])|Makefile[\w.]*|CMakeLists\.txt|meson\.build)")


class SedOnBuildFiles(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.sed-build-files", severity="info",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="sed -i changes {FILE} in {TASK}: a sed that stops matching after an upgrade fails silently; carry a patch instead")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Function.CLASSIFIER):
            if i.Origin.endswith(".bbclass"):
                continue
            for line in i.FuncBodyStripped.splitlines():
                m = BUILD_FILE.search(line)
                # ${D} is the installed files, where sed is the way.
                if m and "$D" not in line:
                    res += self.finding(i.Origin, i.InFileLine,
                                        self.Msg.replace("{FILE}", m.group(1).lstrip("/")).replace("{TASK}", i.FuncName))
        return res


class DevtoolLeftovers(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.devtool-leftovers", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{WHAT} is left over from devtool upgrade: remove it")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Comment.CLASSIFIER):
            if "(example: 'License-Update:" in i.Raw:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{WHAT}", "The License-Update example comment"))
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="SRC_URI"):
            if "Committing-changes-from-do_patch" in i.VarValue:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{WHAT}", "The patch Committing-changes-from-do_patch"))
        return res


class SysrootPathInOptions(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.sysroot-paths", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{VAR} points the build at {PATH}: use the path variables (${includedir}, ${libdir}, STAGING_INCDIR) of the sysroot, not /usr or ${D}")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER):
            # Configure-time options; EXTRA_OEMAKE may install into ${D}.
            if i.VarName not in ("EXTRA_OECONF", "EXTRA_OECMAKE", "EXTRA_OEMESON") or i.Origin.endswith(".bbclass"):
                continue
            for bad in ("${RECIPE_SYSROOT}/usr", "${STAGING_DIR_TARGET}/usr", "${STAGING_DIR_HOST}/usr", "${D}"):
                if bad in i.VarValue:
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{VAR}", i.VarName).replace("{PATH}", bad))
                    break
        return res


# locale-base-* in a ptest dependency is common in merged recipes (glib,
# less, curl), so only the glibc packages themselves.
GLIBC_ONLY = re.compile(r"^glibc(-dev|-utils|-gconv-\S+)?$")


class GlibcHardCoded(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.glibc", severity="error",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{VAR} names {PKG}, which does not exist with musl: put it under :libc-glibc or use the virtual provider")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        # A recipe that limits itself to glibc may name it.
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="COMPATIBLE_HOST"):
            if "musl" in i.VarValue or "gnu" in i.VarValue:
                return []
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER):
            if not i.VarName in ("DEPENDS", "RDEPENDS", "RRECOMMENDS") or i.Origin.endswith(".bbclass"):
                continue
            if any(s.startswith("libc-") for s in i.SubItems):
                continue
            for word in i.VarValueStripped.split():
                if GLIBC_ONLY.match(word):
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{VAR}", i.VarName).replace("{PKG}", word))
        return res


class SystemdUnitsWithoutClass(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.systemd-units", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="{TASK} installs a systemd unit, but the recipe does not inherit systemd, so distros without systemd get it too")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        if "systemd" in inherits(stash, _file):
            return []
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Function.CLASSIFIER):
            if i.FuncName != "do_install" or i.Origin.endswith(".bbclass"):
                continue
            body = i.FuncBodyStripped
            if re.search(r"install\b[^\n]*\.(service|socket|timer)\b", body) and "DISTRO_FEATURES" not in body:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{TASK}", i.FuncName))
        return res


class CveVersionRepeatsPv(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.cve-version", severity="warning",
                         run_on=[Classification.RECIPE],
                         message='CVE_VERSION = "{V}" repeats the version, and goes stale on the next upgrade: drop it, or derive it from PV')

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        version = file_version(_file)
        return [f for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                             attribute=Variable.ATTR_VAR, attributeValue="CVE_VERSION")
                if version and not i.SubItems and i.VarValueStripped == version
                for f in self.finding(i.Origin, i.InFileLine, self.Msg.replace("{V}", version))]


class PendingButSubmitted(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.pending-submitted", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{FILE} says Pending, but its header links a submission ({URL}): Submitted [URL]")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for path, text, item in patches(stash, _file):
            header = text.split("\n---\n")[0].split("\ndiff --git")[0]
            if not re.search(r"^Upstream-Status:\s*Pending", header, re.M):
                continue
            m = re.search(r"https?://\S+/(pull/\d+|-/merge_requests/\d+)|https?://lore\.kernel\.org/\S+", header)
            if m:
                res += self.finding(item.Origin, item.InFileLine,
                                    self.Msg.replace("{FILE}", os.path.basename(path)).replace("{URL}", m.group(0)))
        return res


class StripWithoutReason(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.strip-reason", severity="info",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{VAR} is set without a comment saying why: say why the binaries must not be stripped")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for var in ("INHIBIT_PACKAGE_STRIP", "INHIBIT_PACKAGE_DEBUG_SPLIT", "INHIBIT_SYSROOT_STRIP"):
            for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                       attribute=Variable.ATTR_VAR, attributeValue=var):
                if i.VarValueStripped != "1":
                    continue
                try:
                    with open(i.Origin, encoding="utf-8") as f:
                        before = f.read().splitlines()[:max(i.InFileLine - 1, 0)]
                except (OSError, UnicodeDecodeError):
                    continue
                # A comment above it, past the other INHIBIT_* lines of the
                # same block (go-runtime.inc sets three together).
                while before and before[-1].lstrip().startswith("INHIBIT_"):
                    before.pop()
                if not any(l.lstrip().startswith("#") for l in before[-2:]):
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{VAR}", var))
        return res


class PackageconfigFieldsWrong(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.packageconfig-fields", severity="error",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="PACKAGECONFIG[{FLAG}] {WHY}")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=FlagAssignment.CLASSIFIER):
            if i.VarName != "PACKAGECONFIG" or not i.Flag:
                continue
            value = i.Value.strip().strip('"')
            if "${@" in value:
                continue
            fields = [f.strip() for f in value.split(",")]
            why = ""
            if len(fields) > 6:
                why = f"has {len(fields)} fields, at most 6: an extra comma shifts the ones after it"
            elif len(fields) >= 2 and fields[0] and fields[0] == fields[1]:
                why = "passes the same option to enable and disable: the knob does nothing"
            if why:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{FLAG}", i.Flag).replace("{WHY}", why))
        return res


# Places a distribution keeps its patches: not upstream.
DISTRO_HOSTS = re.compile(r"https?://(?:[\w.-]*\.)?(debian\.org|ubuntu\.com|launchpad\.net|fedoraproject\.org|"
                          r"redhat\.com|opensuse\.org|suse\.com|archlinux\.org|alpinelinux\.org|gentoo\.org)/")


class BackportFromElsewhere(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.backport-source", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="{FILE} says Backport, but {WHY}: a Backport is a commit merged upstream")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for path, text, item in patches(stash, _file):
            m = re.search(r"^Upstream-Status:\s*Backport\b(.*)$", text, re.M)
            if not m:
                continue
            rest = m.group(1).strip()
            why = ""
            if DISTRO_HOSTS.search(rest):
                why = "its URL is a distribution's, not upstream's"
            elif not rest:
                why = "it names no upstream commit or version"
            if why:
                res += self.finding(item.Origin, item.InFileLine,
                                    self.Msg.replace("{FILE}", os.path.basename(path)).replace("{WHY}", why))
        return res


class DuplicateSrcUri(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.srcuri-duplicate", severity="warning",
                         run_on=[Classification.RECIPE, Classification.BBAPPEND],
                         message="SRC_URI {WHAT}")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="SRC_URI"):
            uris = [u for u in i.get_items() if "://" in u]
            seen = set()
            for u in uris:
                base = u.split(";")[0]
                params = [p.split("=")[0] for p in u.split(";")[1:]]
                # gomod:// names a module's version in a parameter: two
                # versions of one module are two downloads (go-mods.inc).
                key = base + "".join(";" + p for p in u.split(";")[1:] if p.startswith("version="))
                if key in seen:
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{WHAT}", f"names {base} twice"))
                seen.add(key)
                twice = {p for p in params if params.count(p) > 1}
                if twice:
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{WHAT}", f"gives {', '.join(sorted(twice))} twice in {base}"))
        return res


class NativePathInTarget(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.native-paths", severity="warning",
                         run_on=[Classification.RECIPE],
                         message="{VAR} uses {NAT} in a target recipe: that is the build host's path, not the target's")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        # Native, cross and canadian recipes run on the build host.
        name = os.path.basename(_file).split("_")[0]
        if is_native(_file) or "cross" in name or "canadian" in name:
            return []
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER):
            if not i.VarName.startswith("EXTRA_OE") or i.Origin.endswith(".bbclass"):
                continue
            if any(s.startswith("class-native") or s.startswith("class-nativesdk") for s in i.SubItems):
                continue
            m = re.search(r"\$\{(\w+_native)\}", i.VarValue)
            if m:
                res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{VAR}", i.VarName).replace("{NAT}", m.group(0)))
        return res


class LocalFileMissing(Rule):
    def __init__(self) -> None:
        super().__init__(id="bodnuti.srcuri-missing-file", severity="error",
                         run_on=[Classification.RECIPE],
                         message="SRC_URI names file://{NAME}, but no such file is beside the recipe: do_fetch fails")

    def check(self, _file: str, stash: Stash) -> List[Rule.Finding]:
        base = os.path.basename(_file)[:-3] if _file.endswith(".bb") else ""
        if not base:
            return []
        pn, _, pv = base.partition("_")
        # BPN, as bitbake.conf derives it: without -native, -cross, -crosssdk
        # and the like, and without nativesdk-.
        bpn = re.sub(r"-(native|nativesdk|cross|crosssdk|cross-canadian(-\S+)?|cross-\S+)$", "", pn)
        bpn = re.sub(r"^nativesdk-", "", bpn)
        here = os.path.dirname(_file)
        # FILESPATH's directories for a recipe without FILESEXTRAPATHS.
        dirs = [os.path.join(here, d) for d in (f"{bpn}-{pv}", bpn, f"{pn}-{pv}", pn, "files")] + [here]
        res = []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER):
            if i.VarName in ("FILESEXTRAPATHS", "FILESPATH", "FILESOVERRIDES"):
                return []
        for i in stash.GetItemsFor(filename=_file, classifier=Variable.CLASSIFIER,
                                   attribute=Variable.ATTR_VAR, attributeValue="SRC_URI"):
            if i.Origin != _file:
                continue
            for u in i.get_items():
                if not u.startswith("file://"):
                    continue
                name = u[len("file://"):].split(";")[0]
                if not name or "$" in name or "*" in name or name.startswith("/"):
                    continue
                if not any(os.path.exists(os.path.join(d, name)) for d in dirs):
                    res += self.finding(i.Origin, i.InFileLine, self.Msg.replace("{NAME}", name))
        return res


# oelint-adv's multilineindent rule crashes on an escaped quote in a
# continued value (libmoo-perl's DESCRIPTION: "...\"Moose\" \), and the
# crash takes every other rule's findings down with it. Patched here, as
# bodnuti's rules are loaded into oelint-adv anyway: the rule skips such a
# file. Drop this once oelint-adv fixes it
# (https://github.com/priv-kweihmann/oelint-adv/issues/967).
def _guarded(check):
    def run(self, _file, stash):
        try:
            return check(self, _file, stash)
        except ValueError:
            return []
    return run


try:  # another oelint-adv version may name it otherwise
    from oelint_adv.rule_base import rule_var_multilineindent as _mli

    _mli.VarMultiLineIndent.check = _guarded(_mli.VarMultiLineIndent.check)
except (ImportError, AttributeError):
    pass
