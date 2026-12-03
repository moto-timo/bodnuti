//! Final variable values from BitBake for layer 2 (designs/PHASE4.md §10):
//! the recipes a patch touches, parsed before and after it, so the model
//! reads what a variable ends up as instead of guessing.
//!
//! Parsing runs the recipes' Python, which comes from the patch. It runs
//! only where nothing else can be reached: in the check container, which
//! has no network and no secret (BODNUTI_SANDBOXED), or under bwrap with
//! no network and only the trees it needs. Without either it does not run.
//! The values go into the request as untrusted text.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::json;

use crate::context::git_out;

const HELPER: &str = include_str!("../assets/bitbake_values.py");
/// Seconds a parse may take; a configuration and a few recipes take 2.
const TIMEOUT: &str = "120";
/// Recipes parsed for one class or include, found with git grep.
const USERS: usize = 3;
const NAMES: usize = 30;
const VALUE_CAP: usize = 300;
/// Distro features a recipe is parsed without, one at a time.
const FEATURES: usize = 6;
/// Always shown: what most false findings guessed.
const ALWAYS: [&str; 5] = ["PACKAGECONFIG", "DEPENDS", "PACKAGES", "S", "LICENSE"];

/// What layer 2 adds: one context item, and the recipes that no longer
/// parse after the patch.
pub struct Values {
    pub text: String,
    pub broken: Vec<(String, String)>,
}

#[derive(Default, Deserialize)]
struct Parsed {
    values: std::collections::BTreeMap<String, Variants>,
    errors: std::collections::BTreeMap<String, String>,
}

type Variants =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, Option<String>>>;

/// The values for the patch `commit` in `tree`, with BitBake at `bitbake`
/// and OE-Core at `oecore`, for the branch the subject names among
/// `branches` (`scarthgap`), else master. None when the patch touches no
/// recipe, class or include.
pub fn values(
    tree: &Path,
    commit: &str,
    diff: &str,
    bitbake: &Path,
    oecore: &Path,
    branches: &[&str],
) -> Result<Option<Values>> {
    let touched: Vec<String> = git_out(tree, &["show", "--format=", "--name-only", commit])?
        .lines()
        .map(String::from)
        .collect();
    let recipes = recipes(tree, commit, &touched);
    if recipes.is_empty() {
        return Ok(None);
    }
    let mut names = ALWAYS.map(String::from).to_vec();
    for n in names_in(diff) {
        if !names.contains(&n) && names.len() < NAMES {
            names.push(n);
        }
    }
    // The distro features the touched recipes test for, to parse them
    // without each: a combination left out (designs/PHASE4.md §10.1).
    let mut features: Vec<String> = Vec::new();
    for r in recipes.iter().filter(|r| touched.contains(r)) {
        for f in features_in(&crate::context::blob(tree, commit, r).unwrap_or_default()) {
            if !features.contains(&f) && features.len() < FEATURES {
                features.push(f);
            }
        }
    }
    let tmp = tempfile::tempdir()?;
    // OE-Core and BitBake as they were on the patch's branch when it was
    // written (its author date; git am made the commit today): a layer
    // names the release series it works with, and BitBake refuses a core
    // of another series, as an older core refuses a newer BitBake.
    let date = git_out(tree, &["log", "-1", "--format=%aI", commit])?;
    let before = format!("--before={}", date.trim());
    let stable = branches.iter().find(|b| {
        **b != "master"
            && git_out(
                oecore,
                &["rev-parse", "--verify", "-q", &format!("origin/{b}")],
            )
            .is_ok()
    });
    let core_ref = stable.map_or("HEAD".to_string(), |b| format!("origin/{b}"));
    let own_core = tree.join("meta/classes-global").is_dir();
    // BitBake as it was when that OE-Core was committed: on master too,
    // as BitBake changes what a core must hold (layer.conf, 2026-11-30).
    let (core, core_date) = if own_core {
        let date = git_out(tree, &["log", "-1", "--format=%cI", &format!("{commit}^")])?;
        (None, date)
    } else {
        let rev = git_out(oecore, &["rev-list", "-1", &before, &core_ref])?;
        let date = git_out(oecore, &["log", "-1", "--format=%cI", rev.trim()])?;
        (
            Some(export(oecore, rev.trim(), &tmp.path().join("oecore"))?),
            date,
        )
    };
    let core_before = format!("--before={}", core_date.trim());
    // OE-Core's own patches are parsed in their own tree.
    let oecore = match &core {
        Some(dir) => dir.as_path(),
        None if own_core => tree,
        None => oecore,
    };
    let branch = match stable {
        Some(_) => bitbake_branch(bitbake, oecore),
        None => Some("HEAD".to_string()),
    };
    let bb = match branch {
        Some(branch) => {
            let rev = git_out(bitbake, &["rev-list", "-1", &core_before, &branch])?;
            Some(export(bitbake, rev.trim(), &tmp.path().join("bitbake"))?)
        }
        None => None,
    };
    let bitbake = bb.as_deref().unwrap_or(bitbake);
    let mut parsed = Vec::new();
    for (state, rev) in [
        ("before", format!("{commit}^")),
        ("after", commit.to_string()),
    ] {
        let w = Worktree::add(tree, &tmp.path().join(state), &rev)?;
        let build = tmp.path().join(format!("build-{state}"));
        parsed.push(parse(
            &w.dir, &recipes, &names, &features, bitbake, oecore, &build,
        )?);
    }
    let after = parsed.pop().unwrap_or_default();
    let before = parsed.pop().unwrap_or_default();
    if let Some(e) = after.errors.get("") {
        bail!("the configuration did not parse: {e}");
    }
    let broken = recipes
        .iter()
        .filter_map(|r| {
            let e = after.errors.get(r)?;
            (!before.errors.contains_key(r) && !unknown_cause(e)).then(|| (r.clone(), e.clone()))
        })
        .collect();
    Ok(Some(Values {
        text: render(&recipes, &touched, &names, &before, &after),
        broken,
    }))
}

/// A parse error that need not be the patch's: a recipe the patch deletes
/// or renames, a file from a layer the minimal set leaves out, or BitBake's
/// bare BBHandledException with no cause. Such an error is not a finding:
/// on the live preview each one was false (pulseaudio removed, meta-ti's
/// includes, elfutils' two :append lines).
fn unknown_cause(error: &str) -> bool {
    error.contains("FileNotFoundError")
        || error.contains("Could not include")
        || error.contains("Could not inherit")
        || error.contains("not found in")
        || error.trim().ends_with("BBHandledException")
}

/// The BitBake release branch an OE-Core release needs: the oldest
/// `origin/X.Y` at or above its sanity.conf's BB_MIN_VERSION (2.8 for
/// 2.8.1, 2.0 for kirkstone's 1.53.1).
fn bitbake_branch(bitbake: &Path, oecore: &Path) -> Option<String> {
    let conf = std::fs::read_to_string(oecore.join("meta/conf/sanity.conf")).ok()?;
    let min = conf
        .lines()
        .find_map(|l| l.trim().strip_prefix("BB_MIN_VERSION"))?
        .trim_start_matches([' ', '='])
        .trim_matches(['"', ' ']);
    let version = |v: &str| -> Option<(u32, u32)> {
        let mut it = v.split('.');
        Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
    };
    let min = version(min)?;
    git_out(bitbake, &["branch", "-r", "--format=%(refname:short)"])
        .ok()?
        .lines()
        .filter_map(|b| Some((version(b.strip_prefix("origin/")?)?, b.to_string())))
        .filter(|(v, _)| *v >= min)
        .min()
        .map(|(_, b)| b)
}

/// The tree of `rev` in `repo`, written to `dir` with git archive: the
/// check container mounts OE-Core and BitBake read-only, where a worktree
/// cannot be added.
fn export(repo: &Path, rev: &str, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut archive = crate::git::command(repo)
        .args(["archive", "--format=tar", rev])
        .stdout(Stdio::piped())
        .spawn()
        .context("git archive")?;
    let tar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(dir)
        .stdin(archive.stdout.take().context("git archive's output")?)
        .status()
        .context("tar")?;
    if !archive.wait()?.success() || !tar.success() {
        bail!("could not export {rev}");
    }
    Ok(dir.to_path_buf())
}

/// A detached worktree, removed when dropped.
struct Worktree {
    repo: PathBuf,
    dir: PathBuf,
}

impl Worktree {
    fn add(repo: &Path, dir: &Path, rev: &str) -> Result<Worktree> {
        git_out(
            repo,
            &[
                "worktree",
                "add",
                "--detach",
                "--quiet",
                &path_str(dir)?,
                rev,
            ],
        )?;
        Ok(Worktree {
            repo: repo.to_path_buf(),
            dir: dir.to_path_buf(),
        })
    }
}

impl Drop for Worktree {
    fn drop(&mut self) {
        if let Ok(dir) = path_str(&self.dir) {
            let _ = git_out(&self.repo, &["worktree", "remove", "--force", &dir]);
        }
    }
}

fn path_str(p: &Path) -> Result<String> {
    p.to_str()
        .map(String::from)
        .context("a temporary path that is not UTF-8")
}

/// The recipes to parse: those the patch touches, and for a class or an
/// include up to USERS recipes that use it.
fn recipes(tree: &Path, commit: &str, touched: &[String]) -> Vec<String> {
    let mut out: Vec<String> = touched
        .iter()
        .filter(|p| p.ends_with(".bb"))
        .cloned()
        .collect();
    for path in touched {
        let name = Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let pattern = if let Some(class) = name.strip_suffix(".bbclass") {
            format!("^inherit .*\\b{class}\\b")
        } else if name.ends_with(".inc") {
            format!("^(require|include) .*{}", name.replace('.', "\\."))
        } else {
            continue;
        };
        let hits = git_out(
            tree,
            &["grep", "-l", "-E", "-e", &pattern, commit, "--", "*.bb"],
        )
        .unwrap_or_default();
        for hit in hits
            .lines()
            .filter_map(|l| l.split_once(':').map(|(_, p)| p))
            .take(USERS)
        {
            if !out.iter().any(|o| o == hit) {
                out.push(hit.to_string());
            }
        }
    }
    out
}

/// The distro features a recipe tests for: the words of the string that
/// follows DISTRO_FEATURES on a line, as in
/// `bb.utils.contains('DISTRO_FEATURES', 'x11 wayland', ...)` or
/// `REQUIRED_DISTRO_FEATURES = "opengl"`.
fn features_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let Some(at) = line.find("DISTRO_FEATURES") else {
            continue;
        };
        let rest = &line[at + "DISTRO_FEATURES".len()..];
        // The next quoted string that is not the variable's own quote.
        let rest = rest.trim_start_matches(['\'', '"']);
        let Some(open) = rest.find(['\'', '"']) else {
            continue;
        };
        let quote = &rest[open..open + 1];
        let body = &rest[open + 1..];
        let Some(close) = body.find(quote) else {
            continue;
        };
        for word in body[..close].split_whitespace() {
            if word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !out.iter().any(|o| o == word)
            {
                out.push(word.to_string());
            }
        }
    }
    out
}

/// Variables the patch assigns, or reads as `${NAME}` or `getVar("NAME")`,
/// on the lines it changes; an override is kept (`RDEPENDS:${PN}`).
fn names_in(diff: &str) -> Vec<String> {
    let mut out = Vec::new();
    let ok = |n: &str| {
        let base = n.split(':').next().unwrap_or("");
        base.len() > 1
            && base.starts_with(|c: char| c.is_ascii_uppercase())
            && base
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_:-${}".contains(c))
    };
    let mut add = |n: &str| {
        if ok(n) && !out.iter().any(|o: &String| o == n) {
            out.push(n.to_string());
        }
    };
    for line in diff.lines() {
        let Some(code) = line.strip_prefix(['+', '-']) else {
            continue;
        };
        if code.starts_with(['+', '-']) {
            continue;
        }
        if let Some(lhs) = code.split(['=', '?', '.', '+']).next() {
            let lhs = lhs.trim();
            if !lhs.contains(' ') && code.contains('=') {
                add(lhs);
            }
        }
        for (open, close) in [("${", "}"), ("getVar(\"", "\""), ("getVar('", "'")] {
            let mut rest = code;
            while let Some(i) = rest.find(open) {
                rest = &rest[i + open.len()..];
                if let Some(j) = rest.find(close) {
                    add(&rest[..j]);
                }
            }
        }
    }
    out
}

/// Runs the helper on the worktree `dir` in a sandbox.
fn parse(
    dir: &Path,
    recipes: &[String],
    names: &[String],
    features: &[String],
    bitbake: &Path,
    oecore: &Path,
    build: &Path,
) -> Result<Parsed> {
    std::fs::create_dir_all(build)?;
    let layers = layers(dir, oecore, recipes);
    let paths: Vec<String> = recipes
        .iter()
        .map(|r| dir.join(r).display().to_string())
        .collect();
    let input = json!({
        "bitbake": bitbake, "build": build, "tree": dir, "layers": layers,
        "recipes": paths, "names": names, "features": features,
    });
    let mut cmd = sandbox(&[bitbake, oecore, dir], build)?;
    cmd.args(["timeout", TIMEOUT, "python3", "-I", "-c", HELPER])
        .current_dir(build)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("starting the BitBake parse")?;
    use std::io::Write;
    child
        .stdin
        .take()
        .context("stdin")?
        .write_all(input.to_string().as_bytes())?;
    let out = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(line) = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("BODNUTI-JSON: "))
    else {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!(
            "the BitBake parse gave no answer: {}",
            err.lines().last().unwrap_or("no output")
        );
    };
    let mut parsed: Parsed = serde_json::from_str(line)?;
    // BitBake logs why the configuration failed and raises only
    // BBHandledException: keep its last ERROR line.
    if let Some(e) = parsed.errors.get_mut("")
        && let Some(why) = format!("{stdout}\n{}", String::from_utf8_lossy(&out.stderr))
            .lines()
            .rev()
            .find_map(|l| l.split_once("ERROR: ").map(|(_, e)| e.to_string()))
    {
        *e = why.chars().take(VALUE_CAP).collect();
    }
    // Back to the paths in the tree, the same before and after.
    let prefix = format!("{}/", dir.display());
    let strip = |p: String| p.strip_prefix(&prefix).map(String::from).unwrap_or(p);
    parsed.values = parsed
        .values
        .into_iter()
        .map(|(k, v)| (strip(k), v))
        .collect();
    parsed.errors = parsed
        .errors
        .into_iter()
        .map(|(k, v)| (strip(k), v))
        .collect();
    Ok(parsed)
}

/// The fewest layers that parse `recipes`: OE-Core's meta, each recipe's
/// own layer and the layers it depends on (LAYERDEPENDS) that are in the
/// same tree. A dependency outside the tree makes the configuration fail,
/// and then there are no values rather than values from a guessed setup.
fn layers(dir: &Path, oecore: &Path, recipes: &[String]) -> Vec<PathBuf> {
    if dir.join("meta/classes-global").is_dir() {
        return vec![dir.join("meta")];
    }
    // Every layer in the tree, by collection name.
    let mut known = std::collections::BTreeMap::new();
    let mut candidates = vec![dir.to_path_buf()];
    candidates.extend(
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path()),
    );
    for p in candidates {
        if let Ok(conf) = std::fs::read_to_string(p.join("conf/layer.conf")) {
            for c in assigned(&conf, "BBFILE_COLLECTIONS").split_whitespace() {
                known.insert(c.to_string(), (p.clone(), conf.clone()));
            }
        }
    }
    let mut out = vec![oecore.join("meta")];
    let mut todo: Vec<String> = known
        .iter()
        .filter(|(_, (p, _))| recipes.iter().any(|r| dir.join(r).starts_with(p)))
        .map(|(c, _)| c.clone())
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(c) = todo.pop() {
        let Some((p, conf)) = known.get(&c) else {
            continue;
        };
        if !seen.insert(c.clone()) {
            continue;
        }
        if !out.contains(p) {
            out.push(p.clone());
        }
        for dep in assigned(conf, &format!("LAYERDEPENDS_{c}")).split_whitespace() {
            // "meta-python:2" style version pins and "core" (OE-Core).
            todo.push(dep.split(':').next().unwrap_or("").to_string());
        }
    }
    out
}

/// The words a layer.conf assigns or appends to `var`, without expanding.
fn assigned(conf: &str, var: &str) -> String {
    conf.lines()
        .filter_map(|l| {
            let rest = l.trim_start().strip_prefix(var)?;
            let rest = rest
                .trim_start()
                .trim_start_matches(['+', '?', ':', '.'])
                .strip_prefix('=')?;
            Some(rest.trim().trim_matches('"').to_string())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The command prefix that keeps the parse from the network and from
/// everything but `ro` (read-only) and `rw`: none inside the check
/// container, bwrap elsewhere.
fn sandbox(ro: &[&Path], rw: &Path) -> Result<Command> {
    if std::env::var_os("BODNUTI_SANDBOXED").is_some() {
        return Ok(Command::new("env"));
    }
    if Command::new("bwrap").arg("--version").output().is_err() {
        bail!("no sandbox: run in the check container, or install bwrap");
    }
    let mut cmd = Command::new("bwrap");
    cmd.args(["--unshare-all", "--die-with-parent", "--new-session"])
        .args(["--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc"])
        .args([
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
        ])
        .args([
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/sbin",
            "/sbin",
        ])
        .args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    for p in ro {
        cmd.arg("--ro-bind").arg(p).arg(p);
    }
    // A worktree's .git names the repository's git directory.
    for p in ro {
        if let Ok(gitdir) = git_out(p, &["rev-parse", "--git-common-dir"]) {
            let g = p.join(gitdir.trim());
            cmd.arg("--ro-bind-try").arg(&g).arg(&g);
        }
    }
    cmd.arg("--bind").arg(rw).arg(rw).arg("--");
    Ok(cmd)
}

/// One block per recipe: each value after the patch, with the value
/// before it when that differs, and a variant's value when it differs
/// from the target's. A recipe the patch does not touch, parsed for a
/// class or include it uses, shows only what the patch changed in it.
fn render(
    recipes: &[String],
    touched: &[String],
    names: &[String],
    before: &Parsed,
    after: &Parsed,
) -> String {
    let quote = |v: &Option<String>| match v {
        None => "unset".to_string(),
        Some(v) => {
            let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut s: String = v.chars().take(VALUE_CAP).collect();
            if s.len() < v.len() {
                s.push_str(" [...]");
            }
            format!("\"{s}\"")
        }
    };
    let mut out = String::new();
    for r in recipes {
        let own = touched.contains(r);
        if let Some(e) = after.errors.get(r) {
            // An error that need not be the patch's would mislead the
            // model as it did on elfutils: left out, with the values.
            if !unknown_cause(e) {
                out.push_str(&format!("{r}\n  does not parse after the patch: {e}\n"));
            }
            continue;
        }
        let mut lines = String::new();
        let Some(variants) = after.values.get(r) else {
            continue;
        };
        let target = variants.get("target");
        // The target first, then the variants where they differ.
        let order = variants
            .iter()
            .filter(|(v, _)| *v == "target")
            .chain(variants.iter().filter(|(v, _)| *v != "target"));
        // A variant BitBake skips, as a recipe whose required distro
        // feature is gone, says so once instead of a value per name.
        for (variant, values) in order.clone() {
            let Some(why) = values.get("__skipped__") else {
                continue;
            };
            let was_skipped = before
                .values
                .get(r)
                .and_then(|b| b.get(variant))
                .is_some_and(|b| b.contains_key("__skipped__"));
            let why = quote(why);
            match (was_skipped, before.values.contains_key(r)) {
                (false, true) => lines.push_str(&format!(
                    "  ({variant}) skipped: {why} (before: not skipped)\n"
                )),
                _ if own => lines.push_str(&format!("  ({variant}) skipped: {why}\n")),
                _ => {}
            }
        }
        for n in names {
            for (variant, values) in order.clone() {
                let Some(v) = values.get(n) else { continue };
                if variant != "target" && target.and_then(|t| t.get(n)) == Some(v) {
                    continue;
                }
                let label = if variant == "target" {
                    n.clone()
                } else {
                    format!("{n} ({variant})")
                };
                // Without a distro feature: only the words that go or come
                // against the target, so a long DEPENDS stays short.
                if variant.starts_with("without ")
                    && let Some(Some(t)) = target.and_then(|t| t.get(n))
                {
                    let words =
                        |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
                    let (t, v) = (words(t), words(v.as_deref().unwrap_or("")));
                    let gone: Vec<&str> = t
                        .iter()
                        .filter(|w| !v.contains(w))
                        .map(String::as_str)
                        .collect();
                    let new: Vec<&str> = v
                        .iter()
                        .filter(|w| !t.contains(w))
                        .map(String::as_str)
                        .collect();
                    let mut change = Vec::new();
                    if !gone.is_empty() {
                        change.push(format!("drops {}", gone.join(" ")));
                    }
                    if !new.is_empty() {
                        change.push(format!("adds {}", new.join(" ")));
                    }
                    if own && !change.is_empty() {
                        lines.push_str(&format!("  {label}: {}\n", change.join(", ")));
                    }
                    continue;
                }
                let was = before
                    .values
                    .get(r)
                    .and_then(|b| b.get(variant))
                    .and_then(|b| b.get(n));
                match was {
                    Some(w) if w != v => lines.push_str(&format!(
                        "  {label} = {} (before: {})\n",
                        quote(v),
                        quote(w)
                    )),
                    _ if own => lines.push_str(&format!("  {label} = {}\n", quote(v))),
                    _ => {}
                }
            }
        }
        if !lines.is_empty() {
            out.push_str(&format!("{r}\n{lines}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_only_clone_is_exported_not_checked_out() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("r");
        std::fs::create_dir_all(repo.join("lib/bb")).unwrap();
        std::fs::write(repo.join("lib/bb/__init__.py"), "x\n").unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "1"]);
        // As the check container mounts it: nothing under .git writable.
        let ro = |mode| {
            for e in ["", "objects", "refs"] {
                std::fs::set_permissions(
                    repo.join(".git").join(e),
                    std::fs::Permissions::from_mode(mode),
                )
                .unwrap();
            }
        };
        ro(0o555);
        let out = export(&repo, "HEAD", &tmp.path().join("out"));
        ro(0o755);
        assert!(out.unwrap().join("lib/bb/__init__.py").is_file());
    }

    #[test]
    fn a_stable_core_gets_its_bitbake_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let bb = tmp.path().join("bb");
        let git = |dir: &Path, args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(dir)
                    .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        std::fs::create_dir_all(&bb).unwrap();
        git(&bb, &["init", "-q"]);
        git(&bb, &["commit", "-q", "--allow-empty", "-m", "x"]);
        for b in ["2.0", "2.8", "2.10"] {
            git(
                &bb,
                &["update-ref", &format!("refs/remotes/origin/{b}"), "HEAD"],
            );
        }
        let core = tmp.path().join("oe");
        std::fs::create_dir_all(core.join("meta/conf")).unwrap();
        let min = |v: &str| {
            std::fs::write(
                core.join("meta/conf/sanity.conf"),
                format!("BB_MIN_VERSION = \"{v}\"\n"),
            )
            .unwrap()
        };
        min("2.8.1");
        assert_eq!(bitbake_branch(&bb, &core).as_deref(), Some("origin/2.8"));
        min("1.53.1");
        assert_eq!(bitbake_branch(&bb, &core).as_deref(), Some("origin/2.0"));
        min("2.19.1");
        assert_eq!(bitbake_branch(&bb, &core), None);
    }

    #[test]
    fn names_come_from_changed_lines_only() {
        let diff = "+PACKAGECONFIG[hotdoc] = \"-Dhotdoc=enabled,-Dhotdoc=disabled,hotdoc-native\"\n\
                    -RDEPENDS:${PN} += \"perl\"\n\
                    +    d.getVar('HOST_CC_ARCH')\n\
                     S = \"${WORKDIR}/git\"\n\
                    ++++ b/x.patch\n\
                    +lower = 1\n";
        let names = names_in(diff);
        assert!(names.contains(&"RDEPENDS:${PN}".to_string()), "{names:?}");
        assert!(names.contains(&"HOST_CC_ARCH".to_string()), "{names:?}");
        assert!(names.contains(&"PN".to_string()), "{names:?}");
        assert!(
            !names
                .iter()
                .any(|n| n == "S" || n == "WORKDIR" || n == "lower"),
            "{names:?}"
        );
    }

    #[test]
    fn only_the_recipe_layer_and_its_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let layer = |name: &str, conf: &str| {
            std::fs::create_dir_all(tmp.path().join(name).join("conf")).unwrap();
            std::fs::write(tmp.path().join(name).join("conf/layer.conf"), conf).unwrap();
        };
        layer(
            "meta-oe",
            "BBFILE_COLLECTIONS += \"openembedded-layer\"\nLAYERDEPENDS_openembedded-layer = \"core\"\n",
        );
        layer(
            "meta-python",
            "BBFILE_COLLECTIONS += \"meta-python\"\nLAYERDEPENDS_meta-python = \"core openembedded-layer:1\"\n",
        );
        layer("meta-gnome", "BBFILE_COLLECTIONS += \"gnome-layer\"\n");
        let got = layers(
            tmp.path(),
            Path::new("/oe"),
            &["meta-python/recipes-devtools/x/x.bb".into()],
        );
        let names: Vec<_> = got
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["meta", "meta-python", "meta-oe"]);
    }

    #[test]
    fn features_come_from_what_the_recipe_tests() {
        let text = "PACKAGECONFIG ??= \"${@bb.utils.filter('DISTRO_FEATURES', 'x11 wayland vulkan', d)}\"\n\
                    REQUIRED_DISTRO_FEATURES = \"opengl\"\n\
                    RDEPENDS:${PN} += \"${@bb.utils.contains('DISTRO_FEATURES', 'systemd', 'foo', '', d)}\"\n\
                    X = \"${@bb.utils.contains('DISTRO_FEATURES', '${PN}', 'a', '', d)}\"\n";
        assert_eq!(
            features_in(text),
            ["x11", "wayland", "vulkan", "opengl", "systemd"]
        );
        assert!(features_in("DEPENDS = \"zlib\"\n").is_empty());
    }

    #[test]
    fn a_variant_without_a_feature_shows_what_differs_or_a_skip() {
        let vals = |pairs: &[(&str, &str)]| -> std::collections::BTreeMap<String, Option<String>> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), Some(v.to_string())))
                .collect()
        };
        let mut after = Parsed::default();
        after.values.insert(
            "a.bb".into(),
            [
                (
                    "target".to_string(),
                    vals(&[("PACKAGECONFIG", "x11 vulkan")]),
                ),
                (
                    "without x11".to_string(),
                    vals(&[("PACKAGECONFIG", "vulkan")]),
                ),
                (
                    "without opengl".to_string(),
                    vals(&[("__skipped__", "missing required distro feature 'opengl'")]),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let text = render(
            &["a.bb".into()],
            &["a.bb".into()],
            &["PACKAGECONFIG".into()],
            &Parsed::default(),
            &after,
        );
        assert!(
            text.contains("  PACKAGECONFIG = \"x11 vulkan\"\n"),
            "{text}"
        );
        assert!(
            text.contains("  PACKAGECONFIG (without x11): drops x11\n"),
            "{text}"
        );
        assert!(
            text.contains("(without opengl) skipped: \"missing required distro feature 'opengl'\""),
            "{text}"
        );
    }

    #[test]
    fn a_parse_error_of_unknown_cause_is_no_finding() {
        assert!(unknown_cause(
            "FileNotFoundError: [Errno 2] file /tmp/x/after/a_1.bb not found"
        ));
        assert!(unknown_cause(
            "bb.parse.ParseError: ParseError at a.bb:13: Could not include required file x.inc"
        ));
        assert!(unknown_cause("BBHandledException"));
        assert!(!unknown_cause(
            "bb.data_smart.ExpansionError: Failure expanding variable SRC_URI"
        ));
    }

    #[test]
    fn a_changed_value_shows_what_it_was() {
        let mut before = Parsed::default();
        let mut after = Parsed::default();
        let v = |s: &str| {
            [("S".to_string(), Some(s.to_string()))]
                .into_iter()
                .collect()
        };
        before.values.insert(
            "a.bb".into(),
            [("target".to_string(), v("x"))].into_iter().collect(),
        );
        after.values.insert(
            "a.bb".into(),
            [
                ("target".to_string(), v("y")),
                ("native".to_string(), v("y")),
            ]
            .into_iter()
            .collect(),
        );
        let text = render(
            &["a.bb".into()],
            &["a.bb".into()],
            &["S".into()],
            &before,
            &after,
        );
        assert_eq!(text, "a.bb\n  S = \"y\" (before: \"x\")\n");
        after.errors.insert("b.bb".into(), "ParseError".into());
        let text = render(&["b.bb".into()], &[], &["S".into()], &before, &after);
        assert!(text.contains("does not parse after the patch: ParseError"));
        // A recipe parsed only for an include shows nothing unchanged.
        let text = render(&["a.bb".into()], &[], &["S".into()], &after, &after);
        assert!(text.is_empty());
        let text = render(&["b.bb".into()], &[], &["S".into()], &before, &after);
        assert!(text.contains("does not parse after the patch: ParseError"));
    }
}
