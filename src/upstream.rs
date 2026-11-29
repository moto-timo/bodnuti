//! The upstream source of a recipe, for the check pass's tools
//! (designs/PHASE4.md §7.1).
//!
//! The recipe comes from the patch and is untrusted like the mail: only
//! its first SRC_URI entry is read, with the file name's PV and BPN and
//! nothing else expanded, and only a host the layer already fetches from
//! is used. The source is stored as a git tree in the clone, so the tools
//! read it with git and never follow a symlink.

use std::path::Path;
use std::process::Command;

use crate::context::blob;
use crate::git;

const REF: &str = "refs/bodnuti/upstream/";

/// Where a recipe's source comes from.
#[derive(Debug, PartialEq)]
enum Source {
    Tarball { url: String, sha256: String },
    Git { url: String, rev: String },
}

/// The tree of `recipe`'s upstream source, fetched on first use, or why
/// there is none.
pub(crate) fn tree(repo: &Path, commit: &str, recipe: &str) -> Result<String, String> {
    let text = blob(repo, commit, recipe).ok_or("no such recipe")?;
    let source = source(recipe, &text)?;
    let (key, host) = match &source {
        Source::Tarball { url, sha256 } => (sha256.clone(), host(url)?),
        Source::Git { url, rev } => (rev.clone(), host(url)?),
    };
    let name = format!("{REF}{key}");
    if let Ok(oid) = git::run(repo, &["rev-parse", "--verify", "-q", &name]) {
        return Ok(oid);
    }
    known_host(repo, commit, host)?;
    let oid = match source {
        Source::Tarball { url, sha256 } => tarball(repo, &url, &sha256)?,
        Source::Git { url, rev } => {
            git::command(repo)
                .env("GIT_HTTP_LOW_SPEED_LIMIT", "1000")
                .env("GIT_HTTP_LOW_SPEED_TIME", "60")
                .args(["fetch", "-q", "--depth", "1", "--no-tags", &url, &rev])
                .status()
                .ok()
                .filter(|s| s.success())
                .ok_or("the git fetch failed")?;
            rev
        }
    };
    git::run(repo, &["update-ref", &name, &oid]).map_err(|_| "could not keep the source")?;
    Ok(oid)
}

/// The source the first SRC_URI entry of `text` names.
fn source(recipe: &str, text: &str) -> Result<Source, String> {
    let name = recipe
        .rsplit('/')
        .next()
        .and_then(|n| n.strip_suffix(".bb"))
        .ok_or("not a recipe")?;
    let (bpn, pv) = name.rsplit_once('_').ok_or("no version in the file name")?;
    let first = value(text, "SRC_URI")
        .and_then(|v| v.split_whitespace().next().map(str::to_owned))
        .ok_or("no SRC_URI")?;
    let entry = first
        .replace("${BP}", &format!("{bpn}-{pv}"))
        .replace("${BPN}", bpn)
        .replace("${PN}", bpn)
        .replace("${PV}", pv);
    if entry.contains('$') {
        return Err(format!(
            "SRC_URI uses a variable bodnuti does not expand: {entry}"
        ));
    }
    let (url, params) = entry.split_once(';').unwrap_or((&entry, ""));
    let param = |k: &str| {
        params
            .split(';')
            .find_map(|p| p.strip_prefix(k)?.strip_prefix('='))
    };
    if let Some(rest) = url.strip_prefix("git://").or(url.strip_prefix("gitsm://")) {
        let rev = value(text, "SRCREV").ok_or("no SRCREV")?;
        if rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("SRCREV is not a commit id".into());
        }
        let protocol = param("protocol").unwrap_or("git");
        if !matches!(protocol, "https" | "http" | "git") {
            return Err("an unsupported git protocol".into());
        }
        return Ok(Source::Git {
            url: format!("{protocol}://{rest}"),
            rev,
        });
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("SRC_URI is neither a tarball nor git".into());
    }
    if ![".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar.zst"]
        .iter()
        .any(|e| url.ends_with(e))
    {
        return Err("SRC_URI is not a tarball".into());
    }
    let sha256 = value(text, "SRC_URI[sha256sum]").ok_or("no sha256sum")?;
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the sha256sum is not a hash".into());
    }
    Ok(Source::Tarball {
        url: url.to_string(),
        sha256: sha256.to_ascii_lowercase(),
    })
}

/// The quoted value of the first plain assignment to `var` (`=`, `?=`,
/// `??=`, `:=`), backslash continuations joined.
fn value(text: &str, var: &str) -> Option<String> {
    let joined = text.replace("\\\n", " ");
    joined.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix(var)?.trim_start();
        let rest = ["??=", "?=", ":=", "="]
            .iter()
            .find_map(|op| rest.strip_prefix(op))?
            .trim();
        let inner = rest.strip_prefix('"')?;
        Some(inner[..inner.find('"')?].trim().to_string())
    })
}

/// The host of `url`, if it is a name rather than an address.
fn host(url: &str) -> Result<&str, String> {
    let rest = url.split_once("://").ok_or("no scheme")?.1;
    let host = rest.split('/').next().unwrap_or("");
    let ok = host.contains('.')
        && !host.contains(['@', ':', '[', '%'])
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if ok {
        Ok(host)
    } else {
        Err("the host is not a plain name".into())
    }
}

/// Whether the layer fetched from `host` before the patch.
fn known_host(repo: &Path, commit: &str, host: &str) -> Result<(), String> {
    let base = format!("{commit}^");
    let pattern = format!("://{host}/");
    let hits = git::run(
        repo,
        &[
            "grep",
            "-l",
            "-F",
            "-e",
            &pattern,
            &base,
            "--",
            "*.bb",
            "*.inc",
            "*.bbclass",
        ],
    )
    .unwrap_or_default();
    if hits.is_empty() {
        Err(format!("the layer fetches nothing from {host}"))
    } else {
        Ok(())
    }
}

/// Fetches, checks and stores a tarball; the tree of its single top
/// directory, or of the whole archive.
// ponytail: no limit on the unpacked size; add one if an archive bomb shows up.
fn tarball(repo: &Path, url: &str, sha256: &str) -> Result<String, String> {
    let tmp = tempfile::tempdir().map_err(|_| "no temporary directory")?;
    let file = tmp.path().join("source");
    let ok = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "--max-redirs",
            "5",
            "--max-filesize",
            "209715200",
            "--max-time",
            "300",
            "-o",
        ])
        .arg(&file)
        .arg(url)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err("the download failed".into());
    }
    let sum = Command::new("sha256sum")
        .arg(&file)
        .output()
        .map_err(|_| "no sha256sum")?;
    if !String::from_utf8_lossy(&sum.stdout).starts_with(sha256) {
        return Err("the download does not match the recipe's sha256sum".into());
    }
    let dir = tmp.path().join("tree");
    std::fs::create_dir(&dir).map_err(|_| "no directory")?;
    let ok = Command::new("tar")
        .args(["-xf"])
        .arg(&file)
        .arg("-C")
        .arg(&dir)
        .args(["--no-same-owner", "--no-same-permissions"])
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err("the archive did not unpack".into());
    }
    let gitdir = git::run(repo, &["rev-parse", "--absolute-git-dir"]).map_err(|_| "no git dir")?;
    let index = tmp.path().join("index");
    let in_tree = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&dir)
            .env("GIT_DIR", &gitdir)
            .env("GIT_WORK_TREE", &dir)
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    in_tree(&["add", "-A", "-f", "."]).ok_or("could not store the source")?;
    let tree = in_tree(&["write-tree"]).ok_or("could not store the source")?;
    // An archive of one directory, as most are: that directory.
    let top = git::run(repo, &["ls-tree", &tree]).unwrap_or_default();
    let mut entries = top.lines();
    if let (Some(only), None) = (entries.next(), entries.next())
        && let Some((meta, _)) = only.split_once('\t')
        && let [_, "tree", oid] = meta.split(' ').collect::<Vec<_>>()[..]
    {
        return Ok(oid.to_string());
    }
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_is_read_from_the_recipe_alone() {
        let orc = "SRC_URI = \"http://gstreamer.freedesktop.org/src/orc/orc-${PV}.tar.xz\"\n\
                   SRC_URI[sha256sum] = \"7ec912ab59af3cc97874c456a56a8ae1eec520c385ec447e8a102b2bd122c90c\"\n";
        assert_eq!(
            source("meta/recipes-devtools/orc/orc_0.4.42.bb", orc),
            Ok(Source::Tarball {
                url: "http://gstreamer.freedesktop.org/src/orc/orc-0.4.42.tar.xz".into(),
                sha256: "7ec912ab59af3cc97874c456a56a8ae1eec520c385ec447e8a102b2bd122c90c".into(),
            })
        );
        let git = "SRC_URI = \"git://github.com/a/b.git;protocol=https;branch=main \\\n  file://x.patch\"\n\
                   SRCREV = \"0123456789abcdef0123456789abcdef01234567\"\n";
        assert_eq!(
            source("r/b_1.0.bb", git),
            Ok(Source::Git {
                url: "https://github.com/a/b.git".into(),
                rev: "0123456789abcdef0123456789abcdef01234567".into(),
            })
        );
        // Nothing bodnuti cannot check.
        assert!(
            source(
                "r/b_1.0.bb",
                "SRC_URI = \"${GNOME_MIRROR}/b-${PV}.tar.xz\"\n"
            )
            .is_err()
        );
        assert!(
            source("r/b_1.0.bb", "SRC_URI = \"https://x.org/b.tar.xz\"\n").is_err(),
            "no hash"
        );
        assert!(
            source(
                "r/b_1.0.bb",
                git.replace("0123456789abcdef", "main").as_str()
            )
            .is_err()
        );
        assert!(host("https://10.0.0.1/x").is_err());
        assert!(host("https://user@x.org/x").is_err());
        assert!(host("https://localhost/x").is_err());
        assert_eq!(
            host("https://files.pythonhosted.org/p"),
            Ok("files.pythonhosted.org")
        );
    }
}
