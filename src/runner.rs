//! Fetching and checking one series (designs/PHASE2.md section 5).
//!
//! Both steps run in the bodnuti image, through the configured container
//! command. The fetch has network access and sees only the series directory;
//! the check has no network. Only computing patch-ids and reading git trees
//! for the path check run on the host, and neither executes anything from
//! the patch.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::applied;
use crate::git;
use crate::kind::Kind;
use crate::report::Report;
use bodnuti::request_pull::{self, Invalid, PullRequest};

use crate::pull;
use crate::series::{NoPatches, Series};
use crate::watch::{CheckResult, Config, Route, SeriesRecord, Status};
use crate::workspace::{patch_ids, resolve_base};

/// The clone patchtest always comes from.
const OECORE: &str = "openembedded-core";

/// trivy's vulnerability database, under the cache directory.
const TRIVY_DB: &str = "trivy";

/// How old the trivy database may get before it is downloaded again.
const TRIVY_DB_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

pub struct Runner<'a> {
    pub config: &'a Config,
}

impl Runner<'_> {
    fn container(&self) -> Result<Command> {
        let (program, args) = self
            .config
            .runner
            .split_first()
            .context("empty runner command")?;
        let mut cmd = Command::new(program);
        cmd.args(args);
        Ok(cmd)
    }

    /// Downloads trivy's vulnerability database into `cache/trivy/` when it
    /// is older than a day, in the image with network. Checks of Django
    /// applications mount it read-only (designs/PHASE2.md §5.3). Returns
    /// whether it downloaded.
    pub fn refresh_trivy_db(&self) -> Result<bool> {
        let dir = self.config.cache.join(TRIVY_DB);
        // A stamp of bodnuti's own: trivy leaves its files untouched when it
        // finds its database still current.
        let stamp = dir.join(".refreshed");
        let fresh = std::fs::metadata(&stamp)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < TRIVY_DB_MAX_AGE);
        if fresh {
            return Ok(false);
        }
        std::fs::create_dir_all(&dir)?;
        let output = self
            .container()?
            .arg("-v")
            .arg(format!("{}:/trivy", dir.display()))
            .args(["--entrypoint", "trivy", &self.config.image])
            .args([
                "fs",
                "--quiet",
                "--cache-dir",
                "/trivy",
                "--download-db-only",
            ])
            .output()
            .context("starting the container to download the trivy database")?;
        if !output.status.success() {
            bail!(
                "trivy fs --download-db-only failed: {}",
                last_line(&output.stderr)
            );
        }
        std::fs::write(&stamp, b"")?;
        Ok(true)
    }

    fn series_dir(&self, list: &str, root: &str) -> PathBuf {
        self.config.state.join("series").join(list).join(root)
    }

    /// The CHECKS a series' report was made with; current when there is
    /// no report to tell, so a missing file never triggers a check.
    /// Whether the series' report holds tool errors: a check that did not
    /// run, which a newer bodnuti may fix, so it is checked again first.
    pub fn had_tool_errors(&self, list: &str, root: &str) -> bool {
        #[derive(serde::Deserialize)]
        struct Errors {
            #[serde(default)]
            tool_errors: Vec<serde::de::IgnoredAny>,
        }
        std::fs::read(self.series_dir(list, root).join("report.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Errors>(&b).ok())
            .is_some_and(|r| !r.tool_errors.is_empty())
    }

    pub fn checks_of(&self, list: &str, root: &str) -> u32 {
        #[derive(serde::Deserialize)]
        struct Version {
            #[serde(default = "one")]
            checks: u32,
        }
        fn one() -> u32 {
            1
        }
        std::fs::read(self.series_dir(list, root).join("report.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Version>(&b).ok())
            .map_or(crate::report::CHECKS, |v| v.checks)
    }

    /// Moves a routed, complete series on to `Checked`, `Duplicate` or
    /// `Unrouted`. An error leaves it `Complete` for the caller to retry.
    /// `members` are the other Message-IDs seen in the series, to fetch its
    /// thread through when lore does not have the root.
    pub fn process(
        &self,
        list: &str,
        route: Route,
        record: &mut SeriesRecord,
        members: &[String],
    ) -> Result<()> {
        let root = record.tracked.root.clone();
        let mut repo_name = record.repo.clone().context("series has no repository")?;
        let mut repo = self.config.cache.join(&repo_name);
        let dir = self.series_dir(list, &root);
        std::fs::create_dir_all(&dir)?;

        let mbox = if record.tracked.joined {
            self.fetch_unthreaded(&dir, &root, members)?
        } else {
            self.fetch(&dir, &root, members)?
        };
        let (series, base, branch, pull) = match Series::load_rooted(&[&mbox], &root) {
            Err(err) if err.downcast_ref::<NoPatches>().is_some() => {
                match self.pull_request(&repo, &mbox, &root)? {
                    Ok((series, pr)) => {
                        let branch = pull::branch(&repo, &pr);
                        (series, pr.base.clone(), branch, Some(pr))
                    }
                    Err(reason) => {
                        record.status = Status::NoPatches;
                        record.reason = Some(reason);
                        return Ok(());
                    }
                }
            }
            loaded => {
                let series = loaded?;
                // Only this series' messages, so the check and later
                // readers of the mbox do not pick another revision of the
                // thread.
                std::fs::write(&mbox, series.mbox())?;
                if route == Route::SubjectTag
                    && record.candidates.len() > 1
                    && let Some(chosen) = self.choose(&record.candidates, &series)?
                {
                    repo = self.config.cache.join(&chosen);
                    record.repo = Some(chosen.clone());
                    repo_name = chosen;
                }
                let base = resolve_base(&repo, &series, None);
                let branch = branch_name(&base);
                (series, base, branch, None)
            }
        };
        let ids = patch_ids(&series)?;
        let mails = mail_ids(&series)?;
        record.branch = Some(branch.clone());
        // A resend is a duplicate only when its mail is unchanged too: a
        // revision that fixes only the author or the commit message changes
        // what patchtest's mail checks find.
        if let Some(earlier) = self.all_known(PATCH_IDS, &ids, list, &root, &repo_name, &branch)?
            && self
                .all_known(MAIL_IDS, &mails, list, &root, &repo_name, &branch)?
                .is_some()
        {
            record.status = Status::Duplicate;
            record.reason = Some(format!(
                "every patch was already checked for {repo_name} {branch} in {earlier}"
            ));
            record.duplicate_of = Some(earlier);
            return Ok(());
        }
        if route == Route::SubjectTag {
            let missing = missing_paths(&repo, &base, &series)?;
            if !missing.is_empty() {
                // A series merged before it was checked fails the path check
                // too: the merge renamed or removed its files.
                let last_seen = crate::lore::parse_time(&record.tracked.last_seen).unwrap_or(0);
                if let Some(landed) =
                    applied::already_applied(&repo, &base, &branch, &series, &ids, last_seen)?
                {
                    record.applied = landed;
                    record.status = Status::Applied;
                    record.reason =
                        Some(format!("already applied to {branch} when it was checked"));
                    return Ok(());
                }
                record.status = Status::Unrouted;
                record.reason = Some(format!(
                    "the series changes paths that do not exist in {repo_name}: {}",
                    missing.join(", ")
                ));
                return Ok(());
            }
        }

        // A series checked after its patches landed, as a re-check or a
        // backfill does, would be checked against a tree that already has
        // them: they fail to apply, or every finding in a renamed recipe
        // looks new. All landed: it is applied, and not checked. Some: it
        // is checked against the branch just before the first of them.
        let last_seen = crate::lore::parse_time(&record.tracked.last_seen).unwrap_or(0);
        let since = last_seen.saturating_sub(applied::LANDED_BEFORE_CHECK_WINDOW_SECS);
        let mut before_landing = None;
        // A landed series bodnuti checked before it landed is checked again
        // like a partly landed one, with the checks only: the model reviews
        // what is still under review (docs/CHECKS.md).
        let mut landed_again = false;
        let mut landed_before = None;
        if pull.is_none() {
            let early = applied::landed(&repo, &base, &branch, &series, &ids, since)
                .unwrap_or_else(|err| {
                    eprintln!("bodnuti: {root}: matching landed patches: {err:#}");
                    Default::default()
                });
            let all = !early.is_empty() && early.len() == series.patches.len();
            landed_again = all && dir.join("report.json").is_file();
            if landed_again {
                landed_before = Some(early.clone());
            }
            if all && !landed_again {
                record.applied = early;
                record.status = Status::Applied;
                record.reason = Some(format!(
                    "every patch had landed on {branch} before it was checked"
                ));
                // A report from an earlier check is of a tree that already
                // had the series, and does not stand.
                for file in ["report.json", "report.txt"] {
                    let _ = std::fs::remove_file(dir.join(file));
                }
                record.result = None;
                self.remember(PATCH_IDS, &ids, list, &root, &repo_name, &branch)?;
                self.remember(MAIL_IDS, &mails, list, &root, &repo_name, &branch)?;
                return Ok(());
            }
            let exact: Vec<&str> = early
                .values()
                .filter(|l| l.exact)
                .map(|l| l.commit.as_str())
                .collect();
            if let Some(first) = earliest(&repo, &exact) {
                before_landing = git::run(&repo, &["rev-parse", &format!("{first}^")]).ok();
            }
        }
        let check_base = pull
            .as_ref()
            .map(|pr| pr.base.as_str())
            .or(before_landing.as_deref());
        // A series that does not apply to its branch is checked on the
        // branch's staging branch (designs/PHASE2.md §5.6); a pull request
        // names its own base.
        let staging = match self.config.repos.get(&repo_name) {
            Some(r) if pull.is_none() && before_landing.is_none() => r.staging_refs(&branch),
            _ => Vec::new(),
        };
        let mut report = self.check(&dir, &repo_name, &root, check_base, &staging)?;
        // The checks that need the network run here, on the host: the
        // container has none (designs/PHASE4.md §12).
        let clone = self.config.cache.join(&repo_name);
        let found: Vec<_> = report
            .applied
            .iter()
            .flat_map(|a| crate::upstream::checks(&clone, a.index, &a.commit))
            .collect();
        let (notes, found): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|f| crate::upstream::is_note(&f.check));
        report.findings.extend(found);
        report.style.extend(notes);
        // The review context goes to the queue, not into the report.
        let mut context = std::mem::take(&mut report.context);
        if landed_again {
            context.clear();
        }
        // A re-check replaces the applied commits: the old ones' refs
        // would never be released.
        let before: Vec<String> = std::fs::read(dir.join("report.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|r| r["applied"].as_array().cloned())
            .into_iter()
            .flatten()
            .filter_map(|a| a["commit"].as_str().map(String::from))
            .collect();
        std::fs::write(dir.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
        let store = crate::review::Store::new(&self.config.state);
        if self.config.review.is_some() {
            // Layer 4's and the check pass's tools read the applied commits
            // later (designs/PHASE3.md §6); a ref keeps them from git gc
            // until the patch's review is stored, which releases it. Only
            // patches that go to the queue.
            for a in report
                .applied
                .iter()
                .filter(|a| context.iter().any(|c| c.index == a.index))
            {
                if let Err(err) = crate::escalate::keep(&clone, &a.commit) {
                    eprintln!("bodnuti: {root}: keeping patch {}: {err:#}", a.index);
                }
            }
        }
        for old in before
            .iter()
            .filter(|c| !report.applied.iter().any(|a| &a.commit == *c))
        {
            crate::escalate::release(&clone, old);
        }
        // Model review only for the branches it is meant for, if listed.
        let wanted = self
            .config
            .review
            .as_ref()
            .is_some_and(|r| r.branches.is_empty() || r.branches.contains(&branch));
        for ctx in context.into_iter().filter(|_| wanted) {
            let queued = crate::review::Queued {
                list: list.to_string(),
                root: root.clone(),
                patch_id: ids
                    .iter()
                    .find(|(_, i)| *i == ctx.index)
                    .map(|(id, _)| id.clone()),
                queued: crate::lore::now(),
                layer1: report
                    .findings
                    .iter()
                    .filter(|f| f.patch == Some(ctx.index))
                    .cloned()
                    .collect(),
                context: ctx,
                repo: Some(clone.clone()),
            };
            let model = self.config.review.as_ref().map_or("", |r| r.model.as_str());
            if let Err(err) = store.enqueue(&queued, model) {
                eprintln!("bodnuti: {root}: queueing patch for review: {err:#}");
            }
        }
        std::fs::write(dir.join("report.txt"), report.text())?;
        record.result = Some(CheckResult::of(&report));
        record.status = Status::Checked;
        // Patches that landed before the check: the scans only see later
        // commits. A series checked after it was merged is applied.
        // Not finding them is no reason to fail the check: the scans may
        // still match later commits.
        match applied::landed(
            &repo,
            &report.base,
            &branch,
            &series,
            &ids,
            last_seen.saturating_sub(applied::LANDED_BEFORE_CHECK_WINDOW_SECS),
        ) {
            Ok(landed) => {
                if landed.len() == series.patches.len() {
                    record.status = Status::Applied;
                }
                record.applied = landed;
            }
            Err(err) => eprintln!("bodnuti: {root}: matching landed patches: {err:#}"),
        }
        // Checked again before its landing: it stays landed as it was.
        if let Some(early) = landed_before {
            record.applied = early;
            record.status = Status::Applied;
        }
        record.reason = pull
            .map(|pr| {
                format!(
                    "pull request: {} {}, {}..{}",
                    pr.url,
                    pr.branch,
                    &pr.base[..12],
                    &pr.head[..12]
                )
            })
            .or(before_landing.map(|b| {
                format!(
                    "checked against {branch} at {}, before the first of its patches that had landed",
                    &b[..b.len().min(12)]
                )
            }));
        self.remember(PATCH_IDS, &ids, list, &root, &repo_name, &branch)?;
        self.remember(MAIL_IDS, &mails, list, &root, &repo_name, &branch)?;
        Ok(())
    }

    /// The first of a tag's candidate repositories in which every path the
    /// series modifies or deletes exists at its base (designs/PHASE2.md
    /// §3.1.1). A candidate without a clone is skipped. None leaves the
    /// first candidate, whose path check then fails with its paths.
    fn choose(&self, candidates: &[String], series: &Series) -> Result<Option<String>> {
        for name in candidates {
            let repo = self.config.cache.join(name);
            if !repo.is_dir() {
                continue;
            }
            let base = resolve_base(&repo, series, None);
            if missing_paths(&repo, &base, series)?.is_empty() {
                return Ok(Some(name.clone()));
            }
        }
        Ok(None)
    }

    /// For a thread without patches, the commits of the pull request its
    /// cover letter names (designs/PHASE2.md §5.0), written over the
    /// thread's mbox, which is kept as `<root>.thread.mbx`. `Err` gives the
    /// reason a thread is not checked: it is no pull request, or one that
    /// cannot be fetched from mail-supplied details or is too large. A
    /// failed fetch is an error, retried.
    fn pull_request(
        &self,
        repo: &Path,
        mbox: &Path,
        root: &str,
    ) -> Result<std::result::Result<(Series, PullRequest), String>> {
        let mut invalid = None;
        let thread = std::fs::read(mbox)?;
        let pr = Series::letters(&thread)
            .iter()
            .find_map(|text| match request_pull::parse(text) {
                Ok(pr) => Some(pr),
                Err(Invalid::NotAPullRequest) => None,
                Err(err) => {
                    invalid.get_or_insert_with(|| err.to_string());
                    None
                }
            });
        let Some(pr) = pr else {
            let attached = Series::attached_patches(&thread);
            if !attached.is_empty() {
                return Ok(Err(format!(
                    "the patch is an attachment ({}), not inline: send it with git send-email",
                    attached.join(", ")
                )));
            }
            return Ok(Err(match invalid {
                Some(why) => format!("the thread has no patches, and {why}"),
                None => "the thread has no patches: a cover letter whose patches were \
                         sent outside its thread, or a pull request without git \
                         request-pull details"
                    .into(),
            }));
        };
        let local = pull::fetch(repo, &pr, root)?;
        let data = pull::mbox(repo, &pr);
        pull::delete(repo, &local);
        let Some(data) = data? else {
            return Ok(Err(format!(
                "a pull request of more than {} commits, not checked",
                pull::MAX_COMMITS
            )));
        };
        std::fs::rename(mbox, mbox.with_extension("thread.mbx"))?;
        std::fs::write(mbox, &data)?;
        Ok(Ok((Series::parse(&data)?, pr)))
    }

    /// `b4 mbox` in the image, saving the thread as `<root>.mbx` in the
    /// series directory. When lore does not have the root (a parent on
    /// another list, say), the thread is fetched through the series' other
    /// messages in turn (designs/PHASE2.md §5.0).
    /// The threads of every member of a series sent unthreaded, merged into
    /// its mbox (designs/PHASE2.md §3.3). A member lore does not have is
    /// left out; none at all is a failure.
    fn fetch_unthreaded(&self, dir: &Path, root: &str, members: &[String]) -> Result<PathBuf> {
        let mut parts = Vec::new();
        let mut error = String::new();
        for (i, id) in std::iter::once(root)
            .chain(members.iter().map(String::as_str))
            .enumerate()
        {
            let name = format!("part-{i}.mbx");
            let part = dir.join(&name);
            if part.exists() {
                std::fs::remove_file(&part)?;
            }
            let output = self
                .container()?
                .arg("-v")
                .arg(format!("{}:/out", dir.display()))
                .args(["--entrypoint", "b4", &self.config.image])
                .args(["mbox", "-o", "/out", "-n", &name, id])
                .output()
                .context("starting the container to fetch the series")?;
            if output.status.success() && part.is_file() {
                parts.push(std::fs::read(&part)?);
            } else if error.is_empty() {
                error = last_line(&output.stderr);
            }
            let _ = std::fs::remove_file(&part);
        }
        if parts.is_empty() {
            bail!("b4 mbox failed: {error}");
        }
        let mbox = dir.join(format!("{root}.mbx"));
        std::fs::write(&mbox, Series::merge_mboxes(&parts))?;
        Ok(mbox)
    }

    fn fetch(&self, dir: &Path, root: &str, members: &[String]) -> Result<PathBuf> {
        let name = format!("{root}.mbx");
        let mbox = dir.join(&name);
        let mut error = String::new();
        for id in std::iter::once(root).chain(members.iter().map(String::as_str)) {
            // A file left by an earlier attempt must not pass for this one.
            if mbox.exists() {
                std::fs::remove_file(&mbox)?;
            }
            // The name is given, because b4 would otherwise derive it from
            // the Message-ID and rewrite some characters, such as `=`.
            let output = self
                .container()?
                .arg("-v")
                .arg(format!("{}:/out", dir.display()))
                .args(["--entrypoint", "b4", &self.config.image])
                .args(["mbox", "-o", "/out", "-n", &name, id])
                .output()
                .context("starting the container to fetch the series")?;
            if output.status.success() && mbox.is_file() {
                return Ok(mbox);
            }
            if error.is_empty() {
                error = last_line(&output.stderr);
            }
        }
        bail!("b4 mbox failed: {error}")
    }

    /// `bodnuti check --json` in the image, without network.
    /// `base` overrides the base the check would choose from subject tags,
    /// for a pull request, which names its own.
    fn check(
        &self,
        dir: &Path,
        repo: &str,
        root: &str,
        base: Option<&str>,
        staging: &[String],
    ) -> Result<Report> {
        let mut cmd = self.container()?;
        cmd.args(["--network", "none", "-v"])
            .arg(format!("{}:/repo", self.config.cache.join(repo).display()))
            .arg("-v")
            .arg(format!("{}:/in:ro", dir.display()));
        if repo != OECORE {
            cmd.arg("-v")
                .arg(format!(
                    "{}:/oecore:ro",
                    self.config.cache.join(OECORE).display()
                ))
                .args(["-e", "BODNUTI_OECORE=/oecore"]);
        }
        // A BitBake clone in the cache gives model review the final
        // values of the variables a patch touches (designs/PHASE4.md §10).
        let bitbake = self.config.cache.join("bitbake");
        if self.config.review.is_some() && bitbake.join("lib/bb").is_dir() {
            cmd.arg("-v")
                .arg(format!("{}:/bitbake:ro", bitbake.display()))
                .args(["-e", "BODNUTI_BITBAKE=/bitbake"]);
        }
        let kind = self.config.repos.get(repo).map_or(Kind::Layer, |r| r.kind);
        let trivy = self.config.cache.join(TRIVY_DB);
        if kind == Kind::DjangoApp && trivy.join("db/trivy.db").is_file() {
            cmd.arg("-v").arg(format!("{}:/trivy:ro", trivy.display()));
        }
        let output = cmd
            .args([&self.config.image, "check", "--json", "--repo", "/repo"])
            .args(["--kind", kind.as_str()])
            // The image's venv for the application (designs/PHASE2.md §5.5).
            .args(
                (kind == Kind::DjangoApp)
                    .then(|| {
                        [
                            "--django-python".to_string(),
                            format!("/opt/django/{repo}/bin/python"),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .args(base.map(|b| ["--base", b]).into_iter().flatten())
            .args(staging.iter().flat_map(|s| ["--staging", s.as_str()]))
            .args(self.config.review.is_some().then_some("--review-context"))
            .arg(format!("/in/{root}.mbx"))
            .output()
            .context("starting the container to check the series")?;
        // Exit 1 means findings and 2 means a checker could not run; both
        // still produce a report. No report at all is a failed run.
        serde_json::from_slice(&output.stdout)
            .with_context(|| format!("check produced no report: {}", last_line(&output.stderr)))
    }

    /// The series every patch-id was first checked in for `repo`'s
    /// `branch`, if all are known from another series. The same patch sent
    /// to two branches (a backport), or to two repositories (a series first
    /// sent to the wrong list), is checked for each.
    fn all_known(
        &self,
        store: &str,
        ids: &[(String, u32)],
        list: &str,
        root: &str,
        repo: &str,
        branch: &str,
    ) -> Result<Option<String>> {
        let this = format!("{list}/{root}");
        let mut first = None;
        for (id, _) in ids {
            let owners = read_owners_in(&self.config.state, store, id)?;
            match owners.iter().find(|o| o.checked_for(list, repo, branch)) {
                Some(o) if o.series != this => first = first.or(Some(o.series.clone())),
                _ => return Ok(None),
            }
        }
        Ok(first)
    }

    /// Records again the patch-ids and mail ids of every checked series,
    /// once: before patch-ids were read from the decoded mail, a
    /// quoted-printable patch was recorded under a patch-id no commit has,
    /// so it was never matched upstream or to a CI run. The marker file
    /// `patch-ids/.decoded` says it was done.
    pub fn reindex_once(
        &self,
        states: &std::collections::BTreeMap<String, crate::watch::ListState>,
    ) -> Result<usize> {
        let marker = self.config.state.join(PATCH_IDS).join(".decoded");
        if marker.exists() {
            return Ok(0);
        }
        let mut done = 0;
        for (list, state) in states {
            for record in state.series.values() {
                if !matches!(record.status, Status::Checked | Status::Applied) {
                    continue;
                }
                let (Some(repo), Some(branch)) = (&record.repo, &record.branch) else {
                    continue;
                };
                let root = &record.tracked.root;
                if !crate::lore::safe_id(root) {
                    continue;
                }
                let mbox = self.series_dir(list, root).join(format!("{root}.mbx"));
                let Ok(series) = Series::load_rooted(&[&mbox], root) else {
                    continue;
                };
                self.remember(PATCH_IDS, &patch_ids(&series)?, list, root, repo, branch)?;
                self.remember(MAIL_IDS, &mail_ids(&series)?, list, root, repo, branch)?;
                done += 1;
            }
        }
        std::fs::create_dir_all(marker.parent().unwrap_or(&self.config.state))?;
        std::fs::write(&marker, "")?;
        Ok(done)
    }

    /// Records the series as the first one checked with each patch-id for
    /// `repo`'s `branch`, with the patch's position in it.
    fn remember(
        &self,
        store: &str,
        ids: &[(String, u32)],
        list: &str,
        root: &str,
        repo: &str,
        branch: &str,
    ) -> Result<()> {
        let dir = self.config.state.join(store);
        std::fs::create_dir_all(&dir)?;
        for (id, index) in ids {
            if read_owners_in(&self.config.state, store, id)?
                .iter()
                .any(|o| o.checked_for(list, repo, branch))
            {
                continue;
            }
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(id))?;
            writeln!(file, "{list}/{root} {branch} {index} {repo}")?;
        }
        Ok(())
    }
}

/// One series a patch-id was checked in.
#[derive(Debug, PartialEq)]
pub struct Owner {
    /// `<list>/<root>`.
    pub series: String,
    /// The branch it was checked for; unknown in records from before
    /// branches were kept.
    pub branch: Option<String>,
    pub index: Option<u32>,
    /// The repository it was checked against; unknown in records from
    /// before repositories were kept.
    pub repo: Option<String>,
}

impl Owner {
    /// Whether this check was for `repo`'s `branch`. A record without a
    /// repository counts for its own list only, which is where such a
    /// record's series was checked.
    fn checked_for(&self, list: &str, repo: &str, branch: &str) -> bool {
        self.branch.as_deref() == Some(branch)
            && match &self.repo {
                Some(r) => r == repo,
                None => self.series.split_once('/').is_some_and(|(l, _)| l == list),
            }
    }
}

/// Every series a patch-id was checked in: one line each, as
/// `<list>/<root> <branch> <index>`.
pub fn read_owners(state: &Path, id: &str) -> Result<Vec<Owner>> {
    read_owners_in(state, PATCH_IDS, id)
}

/// The series' patches by `git patch-id`, under `state/`.
const PATCH_IDS: &str = "patch-ids";

/// The series' patches by their mail (author, summary and commit message),
/// under `state/`.
const MAIL_IDS: &str = "mail-ids";

/// An id of each patch's mail: its author, summary and commit message,
/// hashed by git. Patches whose diffs and mail match are the same patch
/// sent again.
fn mail_ids(series: &Series) -> Result<Vec<(String, u32)>> {
    let mut ids = Vec::new();
    for patch in &series.patches {
        let text = format!(
            "{}\n{}\n{}",
            patch.author_from().unwrap_or_default(),
            patch.summary(),
            patch.commit_message()
        );
        let mut child = git::command(Path::new("."))
            .args(["hash-object", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .context("running git hash-object")?;
        child
            .stdin
            .take()
            .context("git stdin")?
            .write_all(text.as_bytes())?;
        let output = child.wait_with_output()?;
        ids.push((
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
            patch.index,
        ));
    }
    Ok(ids)
}

fn read_owners_in(state: &Path, store: &str, id: &str) -> Result<Vec<Owner>> {
    let text = match std::fs::read_to_string(state.join(store).join(id)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some(Owner {
                series: words.next()?.to_string(),
                branch: words.next().map(String::from),
                index: words.next().and_then(|i| i.parse().ok()),
                repo: words.next().map(String::from),
            })
        })
        .collect())
}

/// The branch a base ref names: `refs/remotes/origin/scarthgap` gives
/// `scarthgap`, `origin/master` gives `master`, and a branch with a slash
/// keeps it: `refs/remotes/origin/scarthgap/go` gives `scarthgap/go`.
fn branch_name(base: &str) -> String {
    let name = base
        .strip_prefix("refs/heads/")
        .or_else(|| {
            base.strip_prefix("refs/remotes/")
                .and_then(|r| r.split_once('/').map(|(_, b)| b))
        })
        .or_else(|| base.split_once('/').map(|(_, b)| b))
        .unwrap_or(base);
    name.to_string()
}

/// The commit of `commits` that the others descend from, the first to land.
fn earliest<'a>(repo: &Path, commits: &[&'a str]) -> Option<&'a str> {
    commits.iter().copied().find(|c| {
        commits
            .iter()
            .all(|o| o == c || git::run(repo, &["merge-base", "--is-ancestor", c, o]).is_ok())
    })
}

/// Paths the series modifies or deletes that do not exist at its base in
/// `repo`. Paths the series itself creates, by adding or renaming a file
/// in an earlier patch or this one, are skipped: they exist in no tree yet.
fn missing_paths(repo: &Path, base: &str, series: &Series) -> Result<Vec<String>> {
    let mut missing = Vec::new();
    let mut created = std::collections::HashSet::new();
    for patch in &series.patches {
        created.extend(patch.added_files());
        for (old, new) in patch.changes() {
            let skip = created.contains(&old) || missing.contains(&old);
            if old != new {
                created.insert(new);
            }
            if skip {
                continue;
            }
            // A missing path is the answer sought, not an error to log.
            let found = git::command(repo)
                .args(["cat-file", "-e"])
                .arg(format!("{base}:{old}"))
                .stderr(std::process::Stdio::null())
                .status()
                .context("running git cat-file")?;
            if !found.success() {
                missing.push(old);
            }
        }
    }
    Ok(missing)
}

/// The most telling line of a failed command's stderr: the first one that
/// mentions an error, since container runtimes follow it with usage hints,
/// else the last line.
fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines
        .iter()
        .find(|l| l.contains("rror"))
        .or(lines.last())
        .map_or_else(String::new, |l| l.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lore::Entry;
    use crate::watch::ListState;

    /// Stands in for `podman run`: answers `b4 mbox` by writing the test
    /// mbox, and `check` by printing a report with one finding.
    const STUB: &str = r#"#!/bin/sh
out=""; root=""; check=0; kind=""; prev=""; trivy=""; db=0; name=""
for a in "$@"; do
  case "$a" in
    *:/out) out="${a%:/out}" ;;
    *:/trivy) trivy="${a%:/trivy}" ;;
    --download-db-only) db=1 ;;
    check) check=1 ;;
  esac
  [ "$prev" = --kind ] && kind="$a"
  [ "$prev" = -n ] && name="$a"
  prev="$a"
  root="$a"
done
if [ "$db" = 1 ]; then mkdir -p "$trivy/db" && : > "$trivy/db/trivy.db"; exit 0; fi
case "$root" in gone@*) echo "Server returned an error: 404" >&2; exit 1 ;; esac
if [ "$check" = 1 ]; then
  echo "$kind" > "$BODNUTI_TEST_REPORT.kind"
  cat "$BODNUTI_TEST_REPORT"; exit 1
fi
cp "$BODNUTI_TEST_MBOX" "$out/$name"
"#;

    const MBOX: &str = "From x Mon Sep 17 00:00:00 2001\nSubject: [PATCH] foo: fix\nMessage-Id: <a@x>\n\n---\n\
                        diff --git a/meta/foo.bb b/meta/foo.bb\n--- a/meta/foo.bb\n+++ b/meta/foo.bb\n@@ -1 +1 @@\n-A = \"1\"\n+A = \"2\"\n";

    const REPORT: &str = r#"{"series":{"cover":null,"patches":[{"subject":"[PATCH] foo: fix","message_id":"a@x","tags":["PATCH"],"version":1,"index":1,"total":1}]},
      "base":"0123456789abcdef","applied":[],"tool_errors":[],"patchtest":{"pass":10,"fail":0,"skip":5},
      "findings":[{"tool":"oelint","check":"oelint.vars.inconspaces","severity":"error","patch":1,"file":"meta/foo.bb","line":1,"message":"Assignment should be ..."}]}"#;

    fn setup() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("stub.sh");
        std::fs::write(&stub, STUB).unwrap();
        let mbox = dir.path().join("in.mbx");
        std::fs::write(&mbox, MBOX).unwrap();
        let report = dir.path().join("report.json");
        std::fs::write(&report, REPORT).unwrap();
        let config: Config = toml::from_str(&format!(
            "image = \"bodnuti\"\nstate = \"{0}/state\"\ncache = \"{0}/cache\"\n\
             runner = [\"env\", \"BODNUTI_TEST_MBOX={2}\", \"BODNUTI_TEST_REPORT={3}\", \"sh\", \"{1}\"]\n\
             [[list]]\nname = \"openembedded-core\"\nrepo = \"openembedded-core\"\n\
             [repos]\nopenembedded-core = \"https://git.openembedded.org/openembedded-core\"\n",
            dir.path().display(),
            stub.display(),
            mbox.display(),
            report.display()
        ))
        .unwrap();
        (dir, config)
    }

    fn routed(root: &str) -> SeriesRecord {
        let mut state = ListState::default();
        let entry = Entry {
            message_id: root.into(),
            subject: "[PATCH] foo: fix".into(),
            in_reply_to: None,
            updated: "2026-10-24T10:00:00Z".into(),
            author: None,
        };
        state.ingest(
            &[entry],
            crate::lore::parse_time("2026-10-24T10:00:00Z").unwrap(),
            900,
        );
        let mut record = state.series.remove(root).unwrap();
        record.repo = Some("openembedded-core".into());
        record
    }

    #[test]
    fn the_earliest_landed_commit_is_the_one_the_others_descend_from() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        git::run(r, &["init", "-q", "-b", "master"]).unwrap();
        let commit = |m: &str| {
            git::run(
                r,
                &[
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@x",
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    m,
                ],
            )
            .unwrap();
            git::run(r, &["rev-parse", "HEAD"]).unwrap()
        };
        let a = commit("a");
        let b = commit("b");
        let c = commit("c");
        assert_eq!(earliest(r, &[&c, &a, &b]), Some(a.as_str()));
        assert_eq!(earliest(r, &[&c]), Some(c.as_str()));
        assert_eq!(earliest(r, &[]), None);
    }

    #[test]
    fn a_resend_is_a_duplicate_only_for_the_same_repository() {
        let owner = |line: &str| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join(PATCH_IDS)).unwrap();
            std::fs::write(dir.path().join(PATCH_IDS).join("id"), line).unwrap();
            read_owners(dir.path(), "id").unwrap().remove(0)
        };
        // Checked against OE-Core after being sent to the wrong list.
        let o = owner("openembedded-core/a@x master 1 openembedded-core\n");
        assert!(o.checked_for("openembedded-core", "openembedded-core", "master"));
        assert!(!o.checked_for("openembedded-devel", "meta-openembedded", "master"));
        assert!(!o.checked_for("openembedded-core", "openembedded-core", "scarthgap"));
        // An older record, without its repository, counts on its own list.
        let old = owner("openembedded-core/a@x master 1\n");
        assert_eq!(old.repo, None);
        assert!(old.checked_for("openembedded-core", "openembedded-core", "master"));
        assert!(!old.checked_for("openembedded-devel", "meta-openembedded", "master"));
    }

    #[test]
    fn a_new_author_is_a_new_mail_for_the_same_diff() {
        let mail = |from: &str| {
            format!(
                "From 1 Mon Sep 17 00:00:00 2001\nFrom: {from}\nSubject: [PATCH] b: upgrade\n\n\
                 Upgrade b.\n---\ndiff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-1\n+2\n"
            )
        };
        let auh = Series::parse(mail("auh <auh@yoctoproject.org>").as_bytes()).unwrap();
        let dev = Series::parse(mail("A Dev <a@example.org>").as_bytes()).unwrap();
        assert_eq!(patch_ids(&auh).unwrap(), patch_ids(&dev).unwrap());
        assert_ne!(mail_ids(&auh).unwrap(), mail_ids(&dev).unwrap());
        assert_eq!(mail_ids(&dev).unwrap(), mail_ids(&dev).unwrap());
    }

    #[test]
    fn branch_names_keep_their_slashes() {
        assert_eq!(branch_name("refs/remotes/origin/scarthgap"), "scarthgap");
        assert_eq!(
            branch_name("refs/remotes/origin/scarthgap/go"),
            "scarthgap/go"
        );
        assert_eq!(branch_name("refs/heads/wrynose/go"), "wrynose/go");
        assert_eq!(branch_name("origin/master"), "master");
        assert_eq!(branch_name("HEAD"), "HEAD");
    }

    #[test]
    fn reports_the_error_line_not_the_usage_hint() {
        let stderr = b"Unable to find image 'x:latest' locally\n\
            docker: Error response from daemon: pull access denied for x\n\nRun 'docker run --help' for more information\n";
        assert_eq!(
            last_line(stderr),
            "docker: Error response from daemon: pull access denied for x"
        );
        assert_eq!(last_line(b"one\ntwo\n"), "two");
    }

    #[test]
    fn a_report_from_older_checks_is_told_apart() {
        let (_dir, config) = setup();
        let runner = Runner { config: &config };
        assert_eq!(
            runner.checks_of("l", "none@x"),
            crate::report::CHECKS,
            "no report"
        );
        let write = |root: &str, json: &str| {
            let d = runner.series_dir("l", root);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("report.json"), json).unwrap();
        };
        write("old@x", r#"{"series": {}}"#);
        assert_eq!(runner.checks_of("l", "old@x"), 1);
        write(
            "new@x",
            &format!(r#"{{"checks": {}}}"#, crate::report::CHECKS),
        );
        assert_eq!(runner.checks_of("l", "new@x"), crate::report::CHECKS);
        assert!(!runner.had_tool_errors("l", "new@x"));
        write(
            "err@x",
            r#"{"tool_errors": [{"tool": "bodnuti", "message": "x"}]}"#,
        );
        assert!(runner.had_tool_errors("l", "err@x"));
    }

    #[test]
    fn fetches_through_another_message_when_lore_lacks_the_root() {
        let (dir, config) = setup();
        let runner = Runner { config: &config };
        let mut record = routed("gone@x");
        let err = runner
            .process("openembedded-core", Route::Fixed, &mut record, &[])
            .unwrap_err();
        assert!(err.to_string().contains("404"), "{err}");

        runner
            .process(
                "openembedded-core",
                Route::Fixed,
                &mut record,
                &["a@x".to_string()],
            )
            .unwrap();
        assert_eq!(record.status, Status::Checked);
        let dir = dir.path().join("state/series/openembedded-core/gone@x");
        assert!(dir.join("gone@x.mbx").is_file());
        assert!(!dir.join("a@x.mbx").exists());
    }

    #[test]
    fn a_thread_without_patches_is_not_a_failure() {
        let (dir, config) = setup();
        std::fs::write(
            dir.path().join("in.mbx"),
            "From x Mon Sep 17 00:00:00 2001\nSubject: [PATCH 00/99] Wrynose pull request\n\
             Message-Id: <a@x>\n\nPlease pull.\n",
        )
        .unwrap();
        let runner = Runner { config: &config };
        let mut record = routed("a@x");
        runner
            .process("openembedded-core", Route::Fixed, &mut record, &[])
            .unwrap();
        assert_eq!(record.status, Status::NoPatches);
        assert!(record.reason.as_deref().unwrap().contains("pull request"));
    }

    #[test]
    fn downloads_the_trivy_database_once_a_day() {
        let (dir, config) = setup();
        let runner = Runner { config: &config };
        assert!(runner.refresh_trivy_db().unwrap());
        assert!(dir.path().join("cache/trivy/db/trivy.db").is_file());
        // Fresh: not downloaded again.
        assert!(!runner.refresh_trivy_db().unwrap());
    }

    #[test]
    fn checks_a_series_then_links_its_resend() {
        let (dir, config) = setup();
        let runner = Runner { config: &config };

        let mut first = routed("a@x");
        runner
            .process("openembedded-core", Route::Fixed, &mut first, &[])
            .unwrap();
        assert_eq!(first.status, Status::Checked);
        let result = first.result.as_ref().unwrap();
        assert_eq!(
            (result.findings, result.errors, result.tool_errors),
            (1, 1, 0)
        );
        // The repository's kind reaches the check.
        let kind = std::fs::read_to_string(dir.path().join("report.json.kind")).unwrap();
        assert_eq!(kind.trim(), "layer");
        let series_dir = dir.path().join("state/series/openembedded-core/a@x");
        assert!(series_dir.join("report.json").is_file());
        assert!(
            std::fs::read_to_string(series_dir.join("report.txt"))
                .unwrap()
                .contains("inconspaces")
        );

        // A v2 with the same diff is the same patch.
        let mut resend = routed("b@x");
        runner
            .process("openembedded-core", Route::Fixed, &mut resend, &[])
            .unwrap();
        assert_eq!(resend.status, Status::Duplicate);
        assert!(
            resend
                .reason
                .as_deref()
                .unwrap()
                .contains("openembedded-core/a@x")
        );
    }

    #[test]
    fn a_backport_of_the_same_patch_is_checked_for_its_branch() {
        let (dir, mut config) = setup();
        let repo = dir.path().join("cache/openembedded-core");
        std::fs::create_dir_all(&repo).unwrap();
        git::run(&repo, &["init", "-q", "-b", "master"]).unwrap();
        std::fs::create_dir_all(repo.join("meta")).unwrap();
        std::fs::write(repo.join("meta/foo.bb"), "A = \"1\"\n").unwrap();
        git::run(&repo, &["add", "."]).unwrap();
        git::run(
            &repo,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@x",
                "commit",
                "-qm",
                "init",
            ],
        )
        .unwrap();
        git::run(&repo, &["branch", "scarthgap"]).unwrap();
        let runner = Runner { config: &config };
        let mut master = routed("m@x");
        runner
            .process("openembedded-core", Route::Fixed, &mut master, &[])
            .unwrap();
        assert_eq!(master.status, Status::Checked);

        // The same diff, sent for scarthgap.
        let backport = dir.path().join("backport.mbx");
        std::fs::write(
            &backport,
            MBOX.replace("[PATCH] foo", "[scarthgap][PATCH] foo"),
        )
        .unwrap();
        for arg in &mut config.runner {
            if arg.starts_with("BODNUTI_TEST_MBOX=") {
                *arg = format!("BODNUTI_TEST_MBOX={}", backport.display());
            }
        }
        let runner = Runner { config: &config };
        let mut stable = routed("s@x");
        runner
            .process("openembedded-core", Route::Fixed, &mut stable, &[])
            .unwrap();
        assert_eq!(stable.status, Status::Checked, "{:?}", stable.reason);
        assert_eq!(stable.branch.as_deref(), Some("scarthgap"));
        let owners = read_owners(
            &config.state,
            &patch_ids(&Series::load(&[&backport]).unwrap()).unwrap()[0].0,
        )
        .unwrap();
        assert_eq!(owners.len(), 2);
        assert_eq!(owners[1].branch.as_deref(), Some("scarthgap"));
        assert_eq!(owners[1].index, Some(1));
    }

    #[test]
    fn a_routed_series_whose_paths_are_not_in_the_repo_is_unrouted() {
        let (dir, config) = setup();
        let repo = dir.path().join("cache/openembedded-core");
        std::fs::create_dir_all(&repo).unwrap();
        git::run(&repo, &["init", "-q", "-b", "master"]).unwrap();
        std::fs::write(repo.join("README"), "x").unwrap();
        git::run(&repo, &["add", "README"]).unwrap();
        git::run(
            &repo,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@x",
                "commit",
                "-qm",
                "init",
            ],
        )
        .unwrap();

        let runner = Runner { config: &config };
        let mut record = routed("c@x");
        runner
            .process("yocto-patches", Route::SubjectTag, &mut record, &[])
            .unwrap();
        assert_eq!(record.status, Status::Unrouted);
        assert!(record.reason.as_deref().unwrap().contains("meta/foo.bb"));
    }

    fn repo_with(dir: &Path, name: &str, file: &str) {
        let repo = dir.join("cache").join(name);
        std::fs::create_dir_all(repo.join(file).parent().unwrap()).unwrap();
        git::run(&repo, &["init", "-q", "-b", "master"]).unwrap();
        std::fs::write(repo.join(file), "A = \"1\"\n").unwrap();
        git::run(&repo, &["add", file]).unwrap();
        git::run(
            &repo,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@x",
                "commit",
                "-qm",
                "init",
            ],
        )
        .unwrap();
    }

    #[test]
    fn the_path_check_skips_files_an_earlier_patch_creates() {
        let dir = tempfile::TempDir::new().unwrap();
        repo_with(dir.path(), "r", "a_1.bb");
        let repo = dir.path().join("cache/r");
        let patch = |index, raw: &str| crate::series::Patch {
            subject: String::new(),
            message_id: None,
            tags: vec![],
            version: 1,
            index,
            total: 3,
            from: None,
            raw: raw.as_bytes().to_vec(),
        };
        // a_1.bb -> a_2.bb -> a_3.bb, as two upgrades in one series; the
        // second also changes a file the first added.
        let series = Series {
            cover: None,
            patches: vec![
                patch(
                    1,
                    "diff --git a/a_1.bb b/a_2.bb\nsimilarity index 90%\nrename from a_1.bb\nrename to a_2.bb\n\
                          diff --git a/a/x.patch b/a/x.patch\nnew file mode 100644\n",
                ),
                patch(
                    2,
                    "diff --git a/a_2.bb b/a_3.bb\nrename from a_2.bb\nrename to a_3.bb\n\
                          diff --git a/a/x.patch b/a/x.patch\n",
                ),
                patch(3, "diff --git a/gone.bb b/gone.bb\n"),
            ],
        };
        assert_eq!(
            missing_paths(&repo, "HEAD", &series).unwrap(),
            vec!["gone.bb"]
        );
    }

    #[test]
    fn the_path_check_picks_among_a_tags_repositories() {
        let (dir, config) = setup();
        // [AUH] names both; the series changes meta/foo.bb.
        repo_with(dir.path(), "auto-upgrade-helper", "upgrade-helper.py");
        repo_with(dir.path(), "openembedded-core", "meta/foo.bb");
        let runner = Runner { config: &config };
        let mut record = routed("a@x");
        record.repo = Some("auto-upgrade-helper".into());
        record.candidates = vec!["auto-upgrade-helper".into(), "openembedded-core".into()];
        runner
            .process("yocto-patches", Route::SubjectTag, &mut record, &[])
            .unwrap();
        assert_eq!(record.repo.as_deref(), Some("openembedded-core"));
        assert_eq!(record.status, Status::Checked);
    }
}
