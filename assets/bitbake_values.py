# Final variable values of a few recipes, for bodnuti's review context
# (designs/PHASE4.md §10). Run by src/bitbake.rs in a sandbox: the recipes
# come from a patch, and parsing them runs their Python.
#
# stdin: {"bitbake": dir, "build": dir, "tree": dir, "layers": [dir],
#         "recipes": [path], "names": [variable], "features": [feature]}
# Each recipe is parsed again without each of "features" in
# DISTRO_FEATURES, and without all of them: variant "without x11".
# stdout, last line: "BODNUTI-JSON: " + {"values": {path: {variant: {name:
#         value}}}, "errors": {path: message}}
import json
import os
import sys

req = json.load(sys.stdin)
sys.path.insert(0, os.path.join(req["bitbake"], "lib"))
build = req["build"]
os.makedirs(os.path.join(build, "conf"), exist_ok=True)
with open(os.path.join(build, "conf", "bblayers.conf"), "w") as f:
    f.write('BBPATH = "${TOPDIR}"\nBBLAYERS = "%s"\n' % " ".join(req["layers"]))
with open(os.path.join(build, "conf", "local.conf"), "w") as f:
    # Parsing needs no host tools; the check container has none of gcc,
    # make or patch, and BitBake would refuse to start without them.
    f.write('MACHINE = "qemux86-64"\nINHERIT:remove = "sanity"\nBB_NO_NETWORK = "1"\n'
            'HOSTTOOLS:forcevariable = ""\nHOSTTOOLS_NONFATAL:forcevariable = ""\n')
os.chdir(build)

import bb.data  # noqa: E402
import bb.parse  # noqa: E402
import bb.tinfoil  # noqa: E402

out = {"values": {}, "errors": {}}


def same_before_and_after(v):
    # The build and the worktree are temporary directories, different
    # before and after the patch; name them, so only real changes differ.
    if v is None:
        return None
    return v.replace(build, "${TOPDIR}").replace(req["tree"], "${LAYER}")


def first_line(e):
    lines = [l for l in str(e).splitlines() if l.strip()]
    return (lines[-1] if lines else type(e).__name__)[:300]


try:
    with bb.tinfoil.Tinfoil(tracking=False) as t:
        t.prepare(config_only=True, quiet=2)
        for path in req["recipes"]:
            variants = {}
            try:
                d = t.parse_recipe_file(path, appends=False)
                todo = [("target", d)]
                extend = (d.getVar("BBCLASSEXTEND") or "").split()
                for v in [v for v in ("native", "nativesdk") if v in extend]:
                    todo.append((v, t.parse_recipe_file("virtual:%s:%s" % (v, path), appends=False)))
                for v, dv in todo:
                    variants[v] = {n: same_before_and_after(dv.getVar(dv.expand(n))) for n in req["names"]}
                # A combination left out: the recipe without the distro
                # features it tests for, one at a time and all together.
                # The recipe's own DISTRO_FEATURES: the configuration's
                # plus the backfilled ones (opengl, wayland, vulkan...).
                base = (t.config_data.getVar("DISTRO_FEATURES") or "").split()
                have = (d.getVar("DISTRO_FEATURES") or "").split()
                present = [f for f in req.get("features", []) if f in have]
                # One at a time, two at a time (vulkan without x11 and
                # wayland), and all together.
                drops = [[f] for f in present]
                drops += [[a, b] for i, a in enumerate(present) for b in present[i + 1:]]
                if len(present) > 2:
                    drops.append(present)
                for drop in drops:
                    name = "without " + " ".join(drop)
                    cd = bb.data.createCopy(t.config_data)
                    cd.setVar("DISTRO_FEATURES", " ".join(f for f in base if f not in drop))
                    # A backfilled feature is dropped by naming it here.
                    cd.appendVar("DISTRO_FEATURES_BACKFILL_CONSIDERED", " " + " ".join(drop))
                    try:
                        dv = t.parse_recipe_file(path, appends=False, config_data=cd)
                        variants[name] = {n: same_before_and_after(dv.getVar(dv.expand(n))) for n in req["names"]}
                    except bb.parse.SkipRecipe as e:
                        variants[name] = {"__skipped__": first_line(e)}
                out["values"][path] = variants
            except Exception as e:  # a recipe that does not parse is a finding
                out["errors"][path] = first_line(e)
except Exception as e:  # the configuration itself did not parse
    out["errors"][""] = first_line(e)
print("BODNUTI-JSON: " + json.dumps(out))
