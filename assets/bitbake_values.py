# Final variable values of a few recipes, for bodnuti's review context
# (designs/PHASE4.md §10). Run by src/bitbake.rs in a sandbox: the recipes
# come from a patch, and parsing them runs their Python.
#
# stdin: {"bitbake": dir, "build": dir, "tree": dir, "layers": [dir],
#         "recipes": [path], "names": [variable]}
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
    f.write('MACHINE = "qemux86-64"\nINHERIT:remove = "sanity"\nBB_NO_NETWORK = "1"\n')
os.chdir(build)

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
                out["values"][path] = variants
            except Exception as e:  # a recipe that does not parse is a finding
                out["errors"][path] = first_line(e)
except Exception as e:  # the configuration itself did not parse
    out["errors"][""] = first_line(e)
print("BODNUTI-JSON: " + json.dumps(out))
