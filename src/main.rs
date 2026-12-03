//! bodnuti: automated patch review for the Yocto Project and OpenEmbedded.

mod applied;
mod autobuilder;
mod bitbake;
mod ci;
mod context;
mod cppcheck;
mod django;
mod djlint;
mod docs;
mod escalate;
mod finding;
mod git;
mod json;
mod kind;
mod metadata;
mod oelint;
mod patchtest;
mod pins;
mod publish;
mod pull;
mod report;
mod review;
mod ruff;
mod runner;
mod shell;
mod srcuri;
mod upstream;
mod verify;
mod watch;
mod workspace;

use bodnuti::{lore, series, track};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::finding::{Checker, Finding, Tool, ToolError, new_findings};
use crate::kind::Kind;
use crate::oelint::Oelint;
use crate::patchtest::Patchtest;
use crate::report::Report;
use crate::series::Series;
use crate::shell::ShellCheck;
use crate::workspace::{Applied, Workspace, resolve_base};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a patch series given as mbox files.
    Check(Box<CheckArgs>),
    /// Find new patch series on lore lists.
    Poll(PollArgs),
    /// Render the watcher's reports as static HTML and copy them to the
    /// web host.
    Publish(PublishArgs),
}

#[derive(Args)]
struct PublishArgs {
    /// The watcher configuration.
    #[arg(long, default_value = "~/.config/bodnuti/watch.toml")]
    config: PathBuf,
    /// Write state/site/ only, even when publish_to is set.
    #[arg(long)]
    local: bool,
}

#[derive(Args)]
struct PollArgs {
    /// The watcher configuration.
    #[arg(long, default_value = "~/.config/bodnuti/watch.toml")]
    config: PathBuf,
    /// Print the series on the given lists, without the configuration or
    /// any state.
    #[arg(long)]
    dry_run: bool,
    /// With --dry-run: how far back to look, in hours.
    #[arg(long, default_value_t = 24)]
    hours: u64,
    /// Also look this many hours back on every list, this once, to check
    /// series from before the watcher started. Series already known are
    /// not checked again.
    #[arg(long, conflicts_with = "dry_run")]
    backfill_hours: Option<u64>,
    /// Check these series (by root Message-ID) again in this run, before
    /// any other, whatever checks they were made with.
    #[arg(long, conflicts_with = "dry_run")]
    recheck: Vec<String>,
    /// With --dry-run: lore inbox names, e.g. openembedded-core.
    lists: Vec<String>,
}

/// Polls every configured list and records its series in the state
/// directory. A list that fails is reported and the others still run.
fn poll(args: PollArgs) -> Result<()> {
    if args.dry_run {
        return poll_dry_run(&args);
    }
    let config = watch::Config::load(&watch::expand(&args.config))?;
    let _lock = watch::Lock::take(&config.state)?;
    refresh_trivy_db(&config);
    report_missing_clones(&config);
    let now = lore::now();
    let mut failed = 0;
    for list in &config.lists {
        let result = (|| -> Result<()> {
            let mut state = watch::ListState::load(&config.state, &list.name)?;
            let mut since = state.since(config.initial_hours, now);
            if let Some(hours) = args.backfill_hours {
                // Both are YYYYMMDDhhmmss, so the earlier sorts first.
                since = since.min(lore::utc(now.saturating_sub(hours * 3600)));
            }
            let entries = safe_entries(lore::fetch(&list.name, &since)?);
            let new = state.ingest(&entries, now, config.settle_minutes * 60);
            state.route(list, &config.repos);
            state.save(&config.state, &list.name)?;
            check_ready(&config, list, &mut state, &args.recheck)?;
            let count = |status| state.series.values().filter(|r| r.status == status).count();
            println!(
                "{}: {} messages, {new} new series; {} waiting, {} checked, {} duplicate, {} unrouted, {} no patches, {} failed",
                list.name,
                entries.len(),
                count(watch::Status::Seen) + count(watch::Status::Complete),
                count(watch::Status::Checked),
                count(watch::Status::Duplicate),
                count(watch::Status::Unrouted),
                count(watch::Status::NoPatches),
                count(watch::Status::Failed),
            );

            Ok(())
        })();
        if let Err(err) = result {
            eprintln!("bodnuti: {}: {err:#}", list.name);
            failed += 1;
        }
    }
    if let Err(err) = scan_applied(&config) {
        eprintln!("bodnuti: matching applied patches: {err:#}");
        failed += 1;
    }
    // GitHub CI of the staging branches (designs/PHASE2.md §5.8); a
    // failure is logged and does not fail the poll.
    if let Err(err) = ci::poll(&config, now) {
        eprintln!("bodnuti: GitHub CI: {err:#}");
    }
    // AutoBuilder builds of staging branches (designs/PHASE2.md §5.7).
    autobuilder::pin_staging_tips(&config);
    if let Err(err) = autobuilder::poll(&config, now) {
        eprintln!("bodnuti: AutoBuilder: {err:#}");
    }
    // Model review after checking, within its time slice (designs/PHASE3.md
    // §3); a failure is logged and does not fail the poll.
    if let Some(review) = &config.review
        && let Err(err) = review::run(review, &config.state, now)
    {
        eprintln!("bodnuti: review: {err:#}");
    }
    if failed > 0 {
        anyhow::bail!("{failed} of {} lists failed", config.lists.len());
    }
    Ok(())
}

/// Marks checked patches that have landed upstream, across all lists.
/// Keeps trivy's database current when a Django application is configured.
/// A failed download is logged and the checks go on with the old database;
/// without one, a series that changes requirements pins reports trivy as
/// not run.
fn refresh_trivy_db(config: &watch::Config) {
    if !config.repos.values().any(|r| r.kind == Kind::DjangoApp) {
        return;
    }
    match (runner::Runner { config }).refresh_trivy_db() {
        Ok(true) => println!("trivy: vulnerability database downloaded"),
        Ok(false) => {}
        Err(err) => eprintln!("bodnuti: trivy database: {err:#}"),
    }
}

/// A configured repository without its clone is a configuration problem,
/// not a failure of its series: say how to fix it, once per poll. Its series
/// wait, their attempts untouched, until the clone exists.
fn report_missing_clones(config: &watch::Config) {
    for (name, repo) in &config.repos {
        let path = config.cache.join(name);
        if !path.is_dir() {
            eprintln!(
                "bodnuti: clone missing: git clone {} {}",
                repo.url,
                path.display()
            );
        }
    }
}

/// Whether a series has a clone to be checked in: its repository's, or one
/// of its candidates'.
fn has_clone(config: &watch::Config, record: &watch::SeriesRecord) -> bool {
    record
        .repo
        .iter()
        .chain(&record.candidates)
        .any(|name| config.cache.join(name).is_dir())
}

fn load_states(
    config: &watch::Config,
) -> Result<std::collections::BTreeMap<String, watch::ListState>> {
    let mut states = std::collections::BTreeMap::new();
    for list in &config.lists {
        states.insert(
            list.name.clone(),
            watch::ListState::load(&config.state, &list.name)?,
        );
    }
    Ok(states)
}

fn scan_applied(config: &watch::Config) -> Result<()> {
    let mut states = load_states(config)?;
    match (runner::Runner { config }).reindex_once(&states) {
        Ok(0) => {}
        Ok(n) => println!("patch-ids: recorded again for {n} checked series"),
        Err(err) => eprintln!("bodnuti: recording patch-ids again: {err:#}"),
    }
    let summary = applied::scan(config, &mut states)?;
    for (name, state) in &states {
        state.save(&config.state, name)?;
    }
    println!(
        "upstream: {} patches applied ({} by patch-id, {} probably), {} series fully applied",
        summary.exact + summary.probable,
        summary.exact,
        summary.probable,
        summary.series_applied
    );
    Ok(())
}

/// Renders the site under the lock, so it never shows a half-written
/// state, then copies it to the web host.
fn publish(args: PublishArgs) -> Result<()> {
    let config = watch::Config::load(&watch::expand(&args.config))?;
    let site = {
        let _lock = watch::Lock::take(&config.state)?;
        publish::render(&config, &load_states(&config)?, lore::now())?
    };
    println!("site: {}", site.display());
    let Some(dest) = config.publish_to.as_deref().filter(|_| !args.local) else {
        return Ok(());
    };
    // The trailing slash copies the directory's contents, not the directory.
    let source = format!("{}/", site.display());
    let status = std::process::Command::new("rsync")
        .args(["-a", "--delete", "--", &source, dest])
        .status()
        .context("running rsync")?;
    if !status.success() {
        anyhow::bail!("rsync to {dest} failed: {status}");
    }
    println!("published to {dest}");
    Ok(())
}

/// Series checked again per list and run when the checks changed.
const RECHECKS_PER_RUN: usize = 12;

/// Fetches and checks every routed, complete series on the list, oldest
/// first, saving the state after each so a crash loses at most one check.
fn check_ready(
    config: &watch::Config,
    list: &watch::ListConfig,
    state: &mut watch::ListState,
    recheck: &[String],
) -> Result<()> {
    let runner = runner::Runner { config };
    // Series another model reviewed are checked and reviewed again, such as
    // after a switch from a hosted model to a local one.
    if let Some(review) = &config.review {
        let store = review::Store::new(&config.state);
        // A review by another model goes, whatever the series' state: a
        // series still checked is reviewed again, one that has landed
        // shows no model review rather than the other model's.
        for r in state.series.values_mut() {
            if store.forget_other(&list.name, &r.tracked.root, &review.model)
                && r.status == watch::Status::Checked
            {
                r.status = watch::Status::Complete;
            }
        }
    }
    // A series checked with older checks is checked again, so a new check
    // reaches every report: an open one, and a landed one bodnuti checked
    // before it landed, against the tree before it (checks only). A few a
    // run, so a new check does not hold the pages back for hours, newest
    // first; but every series whose checks did not all run, as its page
    // shows no result.
    let mut older: Vec<(bool, std::cmp::Reverse<String>, String)> = state
        .series
        .values()
        .filter(|r| match r.status {
            watch::Status::Checked | watch::Status::Applied => {
                runner.checks_of(&list.name, &r.tracked.root) < report::CHECKS
            }
            // A failure may be one a newer bodnuti fixed.
            watch::Status::Failed => r.failed_checks < report::CHECKS,
            _ => false,
        })
        .map(|r| {
            (
                !runner.had_tool_errors(&list.name, &r.tracked.root),
                std::cmp::Reverse(r.tracked.last_seen.clone()),
                r.tracked.root.clone(),
            )
        })
        .collect();
    older.sort();
    let errored = older.iter().filter(|(clean, ..)| !clean).count();
    for (_, _, root) in older.into_iter().take(errored.max(RECHECKS_PER_RUN)) {
        if let Some(r) = state.series.get_mut(&root) {
            r.status = watch::Status::Complete;
            r.attempts = 0;
        }
    }
    // Asked for by hand: checked again whatever their checks.
    for root in recheck {
        if let Some(r) = state.series.get_mut(root)
            && matches!(
                r.status,
                watch::Status::Checked | watch::Status::Applied | watch::Status::Failed
            )
        {
            r.status = watch::Status::Complete;
            r.attempts = 0;
        }
    }
    let mut ready: Vec<(String, String)> = state
        .series
        .values()
        .filter(|r| r.status == watch::Status::Complete && r.repo.is_some())
        .filter(|r| has_clone(config, r))
        .map(|r| (r.tracked.last_seen.clone(), r.tracked.root.clone()))
        .collect();
    ready.sort();
    for (_, root) in ready {
        let mut members: Vec<String> = state
            .root_of
            .iter()
            .filter(|(id, r)| **r == root && **id != root)
            .map(|(id, _)| id.clone())
            .collect();
        members.sort();
        let Some(record) = state.series.get_mut(&root) else {
            continue;
        };
        if let Err(err) = runner.process(&list.name, list.route, record, &members) {
            record.attempts += 1;
            record.reason = Some(format!("{err:#}"));
            if record.attempts >= watch::MAX_ATTEMPTS {
                record.status = watch::Status::Failed;
                record.failed_checks = report::CHECKS;
            }
        }
        println!(
            "  {:?} {}{}",
            record.status,
            record.tracked.subject,
            record
                .reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default()
        );
        state.save(&config.state, &list.name)?;
    }
    Ok(())
}

/// Drops entries whose Message-ID cannot be used as a file name.
fn safe_entries(entries: Vec<lore::Entry>) -> Vec<lore::Entry> {
    entries
        .into_iter()
        .filter(|e| {
            let ok = lore::safe_id(&e.message_id);
            if !ok {
                eprintln!(
                    "bodnuti: skipping a message with an unusable Message-ID: {:?}",
                    e.message_id
                );
            }
            ok
        })
        .collect()
}

/// Lists the series on each list since `hours` ago.
fn poll_dry_run(args: &PollArgs) -> Result<()> {
    if args.lists.is_empty() {
        anyhow::bail!("--dry-run needs at least one list name");
    }
    let since = lore::hours_ago(args.hours);
    for list in &args.lists {
        let safe = safe_entries(lore::fetch(list, &since)?);
        let mut tracker = track::Tracker::default();
        tracker.ingest(&safe);
        println!(
            "{list}: {} messages, {} series",
            safe.len(),
            tracker.series.len()
        );
        let mut series: Vec<_> = tracker.series.values().collect();
        series.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        for s in series {
            let state = if s.complete() { "complete" } else { "partial " };
            println!(
                "  {state} {}/{}  {}  <{}>",
                s.seen.len(),
                s.total,
                s.subject,
                s.root
            );
        }
    }
    Ok(())
}

#[derive(Args)]
struct CheckArgs {
    /// The repository the series targets.
    #[arg(long)]
    repo: PathBuf,
    /// What the repository is, which selects the checks.
    #[arg(long, value_enum, default_value_t = Kind::Layer)]
    kind: Kind,
    /// Commit to apply the series to. Default: a branch named by a subject
    /// tag such as [scarthgap], else origin/HEAD, else HEAD.
    #[arg(long)]
    base: Option<String>,
    /// The staging branch of the branch a series targets, `{branch}`
    /// standing for that branch: origin/{branch}-next stages master on
    /// master-next and scarthgap on scarthgap-next. A series that does not
    /// apply to its branch is checked on the staging branch, at the commit
    /// before the series if it already carries it (designs/PHASE2.md
    /// §5.6). Given more than once, each is tried in order until the series
    /// applies on one. Not used with --base.
    #[arg(long)]
    staging: Vec<String>,
    /// oelint-adv release. Default: the base branch name when the base is a
    /// release branch, else latest.
    #[arg(long)]
    release: Option<String>,
    /// The oelint-adv program to run.
    /// Default: oelint-adv beside the bodnuti executable, else on PATH.
    #[arg(long, env = "BODNUTI_OELINT")]
    oelint: Option<String>,
    /// The ruff program to run, for --kind django-app.
    /// Default: ruff beside the bodnuti executable, else on PATH.
    #[arg(long, env = "BODNUTI_RUFF")]
    ruff: Option<String>,
    /// The djLint program to run, for --kind django-app.
    /// Default: djlint beside the bodnuti executable, else on PATH.
    #[arg(long, env = "BODNUTI_DJLINT")]
    djlint: Option<String>,
    /// The trivy program, for --kind django-app requirements files.
    /// Default: trivy on PATH.
    #[arg(long, env = "BODNUTI_TRIVY", default_value = "trivy")]
    trivy: String,
    /// trivy's cache directory with the vulnerability database, read only.
    #[arg(long, env = "BODNUTI_TRIVY_DB")]
    trivy_db: Option<PathBuf>,
    /// The Python of a venv with the Django application's dependencies, for
    /// --kind django-app (the image has one per application in
    /// /opt/django/<repository>).
    #[arg(long, env = "BODNUTI_DJANGO_PYTHON")]
    django_python: Option<PathBuf>,
    /// The cppcheck program, for --kind c.
    #[arg(long, env = "BODNUTI_CPPCHECK", default_value = "cppcheck")]
    cppcheck: String,
    /// An openembedded-core checkout providing patchtest. Default: the
    /// target repository, when it is openembedded-core.
    #[arg(long, env = "BODNUTI_OECORE")]
    oecore: Option<PathBuf>,
    /// A BitBake checkout: with the review context, add the final values
    /// of the variables a patch touches, parsed before and after it in a
    /// sandbox (designs/PHASE4.md §10). Unset: none.
    #[arg(long, env = "BODNUTI_BITBAKE")]
    bitbake: Option<PathBuf>,
    /// Skip the checks that need the network: whether a Backport's commit
    /// is in an upstream release and whether a Submitted pull request was
    /// merged (designs/PHASE4.md §12). Skipped in the check container,
    /// which has no network; the watcher runs them on the host.
    #[arg(long)]
    offline: bool,
    /// Also gather the context model review needs for each patch
    /// (designs/PHASE3.md §4) into the JSON report.
    #[arg(long)]
    review_context: bool,
    /// Print to stderr the facts model review gathers for each patch, for a
    /// reviewer to read: the upstream commit a Backport names compared with
    /// the carried hunks, a Submitted request's code and whether it merged,
    /// what an upgrade changes in upstream's build files, and with
    /// BODNUTI_BITBAKE the final values of the variables the patch touches.
    /// The Claude Code plugin passes them to Claude.
    #[arg(long)]
    facts: bool,
    /// With --review: review only these patches, by number (e.g. 2,5), to
    /// measure a model on chosen patches of a long series.
    #[arg(long, value_delimiter = ',')]
    review_patches: Vec<u32>,
    /// Write each patch's layer 3 request (designs/PHASE3.md §5.1) to
    /// DIR/<patch>.json, as review sends it: with the guides and docs of
    /// --review-config, without the review rules, which go to the check
    /// pass. With --review it is also sent.
    #[arg(long, value_name = "DIR")]
    review_requests: Option<PathBuf>,
    /// Also review each patch with a model (designs/PHASE3.md §7), with the
    /// [review] settings of --review-config, or --review-endpoint and
    /// --review-model. Model findings never change the exit status. The
    /// series and its context are sent to the endpoint.
    #[arg(long)]
    review: bool,
    /// With --review, judge these findings with the check pass instead of
    /// reviewing: a JSON list of reviews, as a report's "review" holds.
    /// Patches without one are skipped. For measuring the check pass on
    /// findings whose truth is known.
    #[arg(long, value_name = "FILE")]
    review_findings: Option<PathBuf>,
    /// A TOML file with a [review] table, such as the watcher's watch.toml.
    #[arg(long, default_value = "~/.config/bodnuti/watch.toml")]
    review_config: PathBuf,
    /// An OpenAI-compatible endpoint, such as Ollama's
    /// http://localhost:11434/v1. Overrides --review-config's, and then
    /// sends no API key.
    #[arg(long)]
    review_endpoint: Option<String>,
    /// The model to review with. Overrides --review-config's.
    #[arg(long)]
    review_model: Option<String>,
    /// The documentation index of bench/phase3/docs_index.py, for
    /// --review and --review-requests. Overrides --review-config's docs.
    #[arg(long, value_name = "FILE")]
    review_docs: Option<PathBuf>,
    /// The shellcheck command, split on whitespace.
    #[arg(
        long,
        env = "BODNUTI_SHELLCHECK",
        default_value = "docker run --rm -i koalaman/shellcheck:v0.11.0"
    )]
    shellcheck: String,
    /// The Python interpreter with patchtest's requirements installed.
    /// Default: python3 beside the bodnuti executable, else on PATH.
    #[arg(long, env = "BODNUTI_PYTHON")]
    python: Option<String>,
    /// Print the report as JSON instead of text.
    #[arg(long)]
    json: bool,
    /// The b4 program, used to fetch a series by Message-ID.
    /// Default: b4 beside the bodnuti executable, else on PATH.
    #[arg(long, env = "BODNUTI_B4")]
    b4: Option<String>,
    /// A lore Message-ID or URL of any patch in the series, or mbox files:
    /// one b4 mbox, or one `git format-patch` file per patch.
    #[arg(required = true)]
    input: Vec<String>,
}

/// The oelint-adv release for a base like `refs/remotes/origin/scarthgap`.
///
/// Yocto codenames are single lowercase words (`scarthgap`, `blacksail`).
/// Anything else, such as a commit hash given with `--base`, a tag, or a
/// branch like `scarthgap-next`, is not a release oelint-adv knows, so it
/// gets `latest`.
fn release_for(base: &str) -> String {
    match base.rsplit('/').next() {
        Some(name)
            if !matches!(name, "master" | "main")
                && !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_lowercase()) =>
        {
            name.to_string()
        }
        _ => "latest".to_string(),
    }
}

/// A recipe file's directory, name and extension: `dir/foo_1.2.bb` gives
/// `("dir", "foo", "bb")`. Includes and other files give `None`.
fn recipe_key(path: &str) -> Option<(&str, &str, &str)> {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, ext) = file.rsplit_once('.')?;
    if !matches!(ext, "bb" | "bbappend") {
        return None;
    }
    let (name, _version) = stem.rsplit_once('_')?;
    Some((dir, name, ext))
}

/// Recipe upgrades that git shows as a delete and an add rather than a
/// rename, because the recipe changed too much. A deleted `foo_1.0.bb` pairs
/// with an added `foo_2.0.bb` in the same directory, when the series deletes
/// and adds exactly one such file; anything less clear is left unpaired.
fn recipe_upgrades(series: &Series) -> Vec<(String, String)> {
    let deleted: Vec<String> = series
        .patches
        .iter()
        .flat_map(|p| p.deleted_files())
        .collect();
    let added: Vec<String> = series
        .patches
        .iter()
        .flat_map(|p| p.added_files())
        .collect();
    let mut pairs = Vec::new();
    for old in &deleted {
        let Some(key) = recipe_key(old) else { continue };
        let same = |p: &&String| recipe_key(p) == Some(key);
        let olds: Vec<&String> = deleted.iter().filter(same).collect();
        let news: Vec<&String> = added.iter().filter(same).collect();
        if let ([_], [new]) = (olds.as_slice(), news.as_slice()) {
            pairs.push((old.clone(), (*new).clone()));
        }
    }
    pairs
}

/// The files the series touches after it, each once: a file several
/// patches touch would otherwise be checked once per patch, and each of its
/// findings counted as many times, so that the base's could not cancel them.
fn touched_files(series: &Series) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for file in series.patches.iter().flat_map(|p| p.files()) {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    files
}

/// Maps each base path the series touches to its path after the series,
/// following renames across patches (`a` renamed to `b`, then `b` to `c`),
/// and recipe upgrades git did not detect as renames.
fn head_paths(series: &Series) -> HashMap<String, String> {
    let mut head_of: HashMap<String, String> = HashMap::new();
    for patch in &series.patches {
        for (old, new) in patch.changes() {
            let origin = head_of
                .iter()
                .find(|(_, head)| **head == old)
                .map(|(base, _)| base.clone())
                .unwrap_or(old);
            head_of.insert(origin, new);
        }
    }
    for (old, new) in recipe_upgrades(series) {
        head_of.insert(old, new);
    }
    head_of
}

/// What the checkers found the series adds and, for checkers that report
/// fixes, removes.
struct Linted {
    applied: Vec<Applied>,
    findings: Vec<Finding>,
    fixed: Vec<Finding>,
}

/// Runs every checker before and after the series and keeps what is new.
fn lint(
    checkers: &[&dyn Checker],
    workspace: &Workspace,
    series: &Series,
    tool_errors: &mut Vec<ToolError>,
) -> Result<Linted> {
    let files = touched_files(series);
    let head_of = head_paths(series);
    let base_files: Vec<String> = head_of.keys().cloned().collect();

    let tree = workspace.path();
    let before: Vec<_> = checkers
        .iter()
        .map(|c| c.lint(&tree, &base_files))
        .collect();
    // A series that does not apply is a result for its author, not a failure
    // of bodnuti: report it, and skip the checks that need the patched tree.
    let applied = match workspace.apply(series) {
        Ok(applied) => applied,
        Err(err) => {
            let not_applied = err.downcast::<workspace::NotApplied>()?;
            let finding = Finding {
                tool: Tool::Bodnuti,
                check: "bodnuti.apply".into(),
                severity: finding::Severity::Error,
                patch: Some(not_applied.index),
                file: None,
                line: None,
                message: format!(
                    "does not apply to {}: {}",
                    not_applied.base, not_applied.reason
                ),
            };
            return Ok(Linted {
                applied: Vec::new(),
                findings: vec![finding],
                fixed: Vec::new(),
            });
        }
    };
    let after: Vec<_> = checkers.iter().map(|c| c.lint(&tree, &files)).collect();

    let mut findings = Vec::new();
    let mut fixed = Vec::new();
    for ((checker, before), after) in checkers.iter().zip(before).zip(after) {
        match (before, after) {
            (Ok(mut before), Ok(after)) => {
                // Compare a renamed file's findings under its new name, or
                // every existing problem in an upgraded recipe would count as
                // new.
                for f in &mut before {
                    if let Some(head) = f.file.as_ref().and_then(|p| head_of.get(p)) {
                        f.file = Some(head.clone());
                    }
                }
                let after: Vec<Finding> = after
                    .into_iter()
                    .filter(|f| {
                        !checker.touched_files_only()
                            || f.file.as_ref().is_some_and(|p| files.contains(p))
                    })
                    .collect();
                findings.extend(new_findings(&before, after.clone()));
                if checker.reports_fixes() {
                    fixed.extend(new_findings(&after, before));
                }
            }
            (Err(err), _) | (_, Err(err)) => tool_errors.push(ToolError {
                tool: checker.tool(),
                message: format!("{err:#}"),
            }),
        }
    }
    for finding in findings.iter_mut().chain(fixed.iter_mut()) {
        finding.patch = series
            .patches
            .iter()
            .rev()
            .find(|p| finding.file.as_ref().is_some_and(|f| p.files().contains(f)))
            .map(|p| p.index);
    }
    Ok(Linted {
        applied,
        findings,
        fixed,
    })
}

/// A program installed beside the bodnuti executable, else its bare name
/// for a PATH lookup.
///
/// `pip install bodnuti` puts the binary in a venv's bin directory together
/// with that venv's python3, oelint-adv and b4, so the venv works without
/// being activated.
fn sibling(program: &str) -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(program)))
        .filter(|path| path.is_file())
        .and_then(|path| path.to_str().map(String::from))
        .unwrap_or_else(|| program.to_string())
}

fn check(args: CheckArgs) -> Result<Report> {
    // --review-requests writes the request as review sends it: with the
    // guides and docs the review config names, without the review rules.
    let request_config = args
        .review_requests
        .as_ref()
        .and_then(|_| review_config(&args).ok());
    let request_guides = request_config.as_ref().and_then(|c| c.guides.clone());
    // Before any work, so a missing setting fails at once.
    let review_config = args.review.then(|| review_config(&args)).transpose()?;
    let doc_index = args
        .review_docs
        .clone()
        .or_else(|| review_config.as_ref().and_then(|c| c.docs.clone()))
        .or_else(|| request_config.as_ref().and_then(|c| c.docs.clone()))
        .map(|p| context::Docs::load(&watch::expand(&p)))
        .transpose()?;
    let python = args.python.unwrap_or_else(|| sibling("python3"));
    let b4 = args.b4.unwrap_or_else(|| sibling("b4"));
    let series = match args.input.as_slice() {
        [one] if series::is_remote(one) => Series::fetch(&b4, one)?,
        // b4 mbox names the thread it saves after the Message-ID it was
        // given: check that message's revision, not the thread's first.
        [one] if one.ends_with(".mbx") && one.contains('@') => {
            let name = Path::new(one)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            Series::load_rooted(&args.input, name)?
        }
        inputs => Series::load(inputs)?,
    };
    let mut base = resolve_base(&args.repo, &series, args.base.as_deref());
    // The release is the target branch's, wherever the series is checked.
    let release = args.release.unwrap_or_else(|| release_for(&base));
    // Chosen before any checker runs, so every one sees the same base.
    let mut staged = None;
    if args.base.is_none() {
        for staging in &args.staging {
            if let Some((on, how)) = workspace::staged_base(&args.repo, &base, staging, &series)? {
                base = on;
                staged = Some(how);
                break;
            }
        }
    }
    let workspace = Workspace::create(&args.repo, &base)?;
    let mut tool_errors = Vec::new();

    let oecore = args.oecore.unwrap_or_else(|| args.repo.clone());
    let same = |a: &PathBuf, b: &PathBuf| a.canonicalize().ok() == b.canonicalize().ok();
    let patchtest = Patchtest {
        python: python.clone(),
        oecore_target: same(&oecore, &args.repo),
        oecore: oecore.clone(),
        mbox_only: !args.kind.is_layer(),
    };
    let (mut findings, patchtest_counts) = match patchtest.run(&args.repo, &workspace.base, &series)
    {
        Ok((findings, counts)) => (findings, Some(counts)),
        Err(err) => {
            tool_errors.push(ToolError {
                tool: Tool::Patchtest,
                message: format!("{err:#}"),
            });
            (Vec::new(), None)
        }
    };

    let oelint = Oelint {
        program: args.oelint.unwrap_or_else(|| sibling("oelint-adv")),
        release,
    };
    let shellcheck = ShellCheck {
        command: args
            .shellcheck
            .split_whitespace()
            .map(String::from)
            .collect(),
    };
    let docs = docs::Docs {
        python: python.clone(),
    };
    let ruff = ruff::Ruff {
        program: args.ruff.clone().unwrap_or_else(|| sibling("ruff")),
        layer: false,
    };
    let layer_ruff = ruff::Ruff {
        program: args.ruff.unwrap_or_else(|| sibling("ruff")),
        layer: true,
    };
    let djlint = djlint::Djlint {
        program: args.djlint.unwrap_or_else(|| sibling("djlint")),
    };
    let pins = pins::Pins {
        program: args.trivy,
        db: args.trivy_db,
    };
    let django = django::Django {
        python: args.django_python,
    };
    let cppcheck = cppcheck::Cppcheck {
        program: args.cppcheck,
    };
    let checkers: Vec<&dyn Checker> = match args.kind {
        Kind::Layer => vec![&oelint, &shellcheck, &layer_ruff, &docs],
        Kind::DjangoApp => vec![&shellcheck, &ruff, &djlint, &pins, &django],
        Kind::Python => vec![&shellcheck, &ruff, &json::Json],
        Kind::C => vec![&shellcheck, &cppcheck],
    };
    let linted = lint(&checkers, &workspace, &series, &mut tool_errors)?;
    findings.extend(linted.findings);
    if args.kind.is_layer() {
        findings.extend(srcuri::leftover_files(&workspace.path(), &series));
        findings.extend(metadata::check(&series, &oelint.release));
    }
    findings.sort_by(|a, b| {
        (a.patch, a.severity, &a.file, a.line).cmp(&(b.patch, b.severity, &b.file, b.line))
    });
    if !args.offline && std::env::var_os("BODNUTI_SANDBOXED").is_none() {
        for a in &linted.applied {
            findings.extend(upstream::checks(&workspace.path(), a.index, &a.commit));
        }
    }
    // Style findings are kept apart and not counted (designs/PHASE2.md
    // §6.1.1).
    let (style, mut findings): (Vec<Finding>, Vec<Finding>) = findings.into_iter().partition(|f| {
        (f.tool == Tool::Oelint && oelint::is_style(&f.check)) || upstream::is_note(&f.check)
    });
    let mut context = Vec::new();
    if args.review_context || args.review || args.review_requests.is_some() || args.facts {
        for a in &linted.applied {
            match context::gather(&workspace.path(), a.index, &a.commit) {
                Ok(mut c) => {
                    if let Some(bb) = &args.bitbake {
                        match bitbake::values(
                            &workspace.path(),
                            &a.commit,
                            &c.diff,
                            bb,
                            &oecore,
                            &series.branch_candidates(),
                        ) {
                            Ok(Some(v)) => {
                                if !v.text.is_empty() {
                                    c.add("bitbake", "values", &v.text);
                                }
                                for (recipe, error) in v.broken {
                                    findings.push(Finding {
                                        tool: Tool::Bodnuti,
                                        check: "bodnuti.bitbake.parse".into(),
                                        severity: finding::Severity::Error,
                                        patch: Some(a.index),
                                        file: Some(recipe),
                                        line: None,
                                        message: format!(
                                            "BitBake no longer parses the recipe: {error}"
                                        ),
                                    });
                                }
                            }
                            Ok(None) => {}
                            // Context for the model only: a note on its
                            // review, never a check that did not run.
                            Err(err) => c.notes.push(format!("no BitBake values: {err:#}")),
                        }
                    }
                    context::add_series(&mut c, &series);
                    if let Some(index) = &doc_index {
                        context::add_docs(&mut c, index);
                    }
                    context.push(c)
                }
                Err(err) => tool_errors.push(ToolError {
                    tool: Tool::Bodnuti,
                    message: format!("review context for patch {}: {err:#}", a.index),
                }),
            }
        }
    }
    if args.facts {
        for ctx in &mut context {
            if !args.offline {
                upstream::add_commits(ctx, &workspace.path());
                upstream::add_build_diff(ctx, &workspace.path());
            }
            for item in ctx
                .items
                .iter()
                .filter(|i| i.kind == "bitbake" || i.kind.starts_with("upstream-"))
            {
                eprintln!(
                    "== facts, patch {}: {} {}\n{}\n",
                    ctx.index,
                    item.kind,
                    item.path,
                    item.text.trim_end()
                );
            }
        }
    }
    if let Some(dir) = &args.review_requests {
        std::fs::create_dir_all(dir)?;
        for ctx in &context {
            let layer1: Vec<Finding> = findings
                .iter()
                .filter(|f| f.patch == Some(ctx.index))
                .cloned()
                .collect();
            let request = review::messages(ctx, &layer1, request_guides.as_deref(), false);
            std::fs::write(
                dir.join(format!("{}.json", ctx.index)),
                serde_json::to_vec(&request)?,
            )?;
        }
    }
    let excerpts = report::excerpts(
        &workspace.path(),
        &findings.iter().chain(&style).cloned().collect::<Vec<_>>(),
    );

    let mut review = Vec::new();
    if let Some(config) = &review_config {
        let client = review::Client::new(config)?;
        let escalation = review::escalation_client(config)?;
        let checker = config
            .check
            .as_deref()
            .map(review::Client::new)
            .transpose()?;
        let tree = workspace.path();
        let given: Option<Vec<review::Review>> = args
            .review_findings
            .as_ref()
            .map(|f| -> Result<_> { Ok(serde_json::from_slice(&std::fs::read(f)?)?) })
            .transpose()?;
        let (mut down, mut why_down) = (0, String::new());
        for ctx in context
            .iter()
            .filter(|c| args.review_patches.is_empty() || args.review_patches.contains(&c.index))
        {
            if down >= review::DOWN_AFTER {
                review.push(review::Review::not_reviewed(
                    ctx.index,
                    &client.model,
                    &format!("not asked: no answer twice in a row ({why_down})"),
                ));
                continue;
            }
            let layer1: Vec<Finding> = findings
                .iter()
                .filter(|f| f.patch == Some(ctx.index))
                .cloned()
                .collect();
            let given = match &given {
                Some(given) => match given.iter().find(|r| r.index == ctx.index) {
                    Some(r) => Some(r.clone()),
                    None => continue,
                },
                None => None,
            };
            let q = review::Queued {
                list: String::new(),
                root: String::new(),
                patch_id: None,
                queued: 0,
                layer1,
                context: ctx.clone(),
                repo: Some(tree.clone()),
            };
            let answer = review::pipeline(
                &client,
                checker.as_ref().unwrap_or(&client),
                escalation.as_ref(),
                config,
                &q,
                config.guides.as_deref(),
                given,
                std::time::Instant::now() + std::time::Duration::from_secs(3600),
            );
            down = match &answer {
                Err(review::CallError::Unavailable(e)) => {
                    why_down = e.clone();
                    down + 1
                }
                _ => 0,
            };
            review.push(answer.unwrap_or_else(|e| {
                let why = match e {
                    review::CallError::RateLimited => "rate limited".to_string(),
                    review::CallError::Unavailable(e) | review::CallError::Failed(e) => e,
                };
                review::Review::not_reviewed(ctx.index, &client.model, &why)
            }));
        }
        if !args.review_context {
            context.clear();
        }
    }

    Ok(Report {
        checks: report::CHECKS,
        series,
        base: workspace.base.clone(),
        applied: linted.applied,
        findings,
        tool_errors,
        patchtest: patchtest_counts,
        fixed: linted.fixed,
        style,
        excerpts,
        staged,
        context,
        review,
    })
}

/// The [review] settings for `check --review`: the file's, with the
/// endpoint and model given on the command line taking precedence. A
/// different endpoint does not get the file's key.
fn review_config(args: &CheckArgs) -> Result<review::ReviewConfig> {
    #[derive(serde::Deserialize)]
    struct File {
        review: Option<review::ReviewConfig>,
    }
    let path = watch::expand(&args.review_config);
    let from_file = match std::fs::read_to_string(&path) {
        Ok(text) => {
            toml::from_str::<File>(&text)
                .with_context(|| format!("parsing {}", path.display()))?
                .review
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut config = match (from_file, &args.review_endpoint) {
        (Some(mut c), Some(endpoint)) => {
            if c.endpoint != *endpoint {
                c.api_key_file = None;
            }
            c.endpoint = endpoint.clone();
            c
        }
        (Some(c), None) => c,
        (None, Some(endpoint)) => review::ReviewConfig::local(endpoint),
        (None, None) => anyhow::bail!(
            "--review needs a [review] table in {} or --review-endpoint",
            path.display()
        ),
    };
    if let Some(model) = &args.review_model {
        config.model = model.clone();
    }
    if config.model.is_empty() {
        anyhow::bail!("--review needs a model: --review-model or model in [review]");
    }
    config.guides = config.guides.map(|g| watch::expand(&g));
    Ok(config)
}

fn main() -> ExitCode {
    let args = match Cli::parse().command {
        Command::Check(args) => *args,
        Command::Publish(args) => {
            return match publish(args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("bodnuti: {err:#}");
                    ExitCode::from(2)
                }
            };
        }
        Command::Poll(args) => {
            return match poll(args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("bodnuti: {err:#}");
                    ExitCode::from(2)
                }
            };
        }
    };
    let json = args.json;
    let report = match check(args) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("bodnuti: {err:#}");
            return ExitCode::from(2);
        }
    };
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(err) => {
                eprintln!("bodnuti: {err}");
                return ExitCode::from(2);
            }
        }
    } else {
        print!("{}", report.text());
    }
    ExitCode::from(report.exit_code())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review_args(file: &str, endpoint: Option<&str>, model: Option<&str>) -> CheckArgs {
        let mut argv = vec!["bodnuti", "check", "--repo", ".", "--review"];
        argv.extend(["--review-config", file]);
        argv.extend(endpoint.into_iter().flat_map(|e| ["--review-endpoint", e]));
        argv.extend(model.into_iter().flat_map(|m| ["--review-model", m]));
        argv.push("x.mbx");
        match Cli::parse_from(argv).command {
            Command::Check(args) => *args,
            _ => unreachable!(),
        }
    }

    #[test]
    fn the_review_profiles_parse() {
        for entry in std::fs::read_dir("config/review").unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "toml") {
                let c = review_config(&review_args(path.to_str().unwrap(), None, None));
                assert!(c.is_ok(), "{}: {:?}", path.display(), c.err());
            }
        }
    }

    #[test]
    fn another_review_endpoint_does_not_get_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("watch.toml");
        std::fs::write(
            &file,
            "image = \"x\"\n[review]\nendpoint = \"https://hosted/v1\"\n\
             api_key_file = \"/k\"\nmodel = \"big\"\n",
        )
        .unwrap();
        let file = file.to_str().unwrap();
        let c = review_config(&review_args(file, None, None)).unwrap();
        assert_eq!(c.api_key_file.as_deref(), Some(Path::new("/k")));
        let c = review_config(&review_args(
            file,
            Some("http://localhost:11434/v1"),
            Some("m"),
        ))
        .unwrap();
        assert_eq!(c.api_key_file, None);
        assert_eq!(
            (c.endpoint.as_str(), c.model.as_str()),
            ("http://localhost:11434/v1", "m")
        );
        let missing = dir.path().join("none.toml");
        assert!(review_config(&review_args(missing.to_str().unwrap(), None, None)).is_err());
        assert!(
            review_config(&review_args(
                missing.to_str().unwrap(),
                Some("http://l/v1"),
                None
            ))
            .is_err()
        );
    }

    fn patch(changes: &str) -> crate::series::Patch {
        let raw = format!("From x Mon Sep 17 00:00:00 2001\nSubject: [PATCH] x\n\n{changes}");
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), raw).unwrap();
        Series::load(&[file.path()]).unwrap().patches.remove(0)
    }

    #[test]
    fn a_file_several_patches_touch_is_checked_once() {
        let mail = |n: u32, body: &str| {
            format!(
                "From {n} Mon Sep 17 00:00:00 2001\nFrom: A <a@x>\nSubject: [PATCH {n}/2] python3: x\n\n\
                 x\n---\n{body}\n"
            )
        };
        let rename = "diff --git a/python3_3.14.7.bb b/python3_3.14.8.bb\n\
            similarity index 90%\nrename from python3_3.14.7.bb\nrename to python3_3.14.8.bb\n";
        let change = "diff --git a/python3_3.14.8.bb b/python3_3.14.8.bb\n\
            --- a/python3_3.14.8.bb\n+++ b/python3_3.14.8.bb\n@@ -1 +1 @@\n-a\n+b\n";
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), mail(1, rename) + &mail(2, change)).unwrap();
        let series = Series::load(&[file.path()]).unwrap();
        assert_eq!(touched_files(&series), ["python3_3.14.8.bb"]);
    }

    #[test]
    fn a_series_waits_for_a_missing_clone() {
        let dir = tempfile::tempdir().unwrap();
        let config: watch::Config = toml::from_str(&format!(
            "image = \"i\"\nstate = \"{0}/state\"\ncache = \"{0}/cache\"\n\
             [[list]]\nname = \"yocto-patches\"\nroute = \"subject-tag\"\n\
             [repos]\nmeta-security = \"u\"\nauto-upgrade-helper = \"u\"\nopenembedded-core = \"u\"\n",
            dir.path().display()
        ))
        .unwrap();
        let mut record: watch::SeriesRecord = serde_json::from_value(serde_json::json!({
            "root": "a@x", "subject": "[meta-security][PATCH] x", "total": 1, "seen": [1],
            "last_seen": "2026-10-24T10:00:00Z", "status": "complete", "repo": "meta-security",
        }))
        .unwrap();
        assert!(!has_clone(&config, &record));
        std::fs::create_dir_all(dir.path().join("cache/meta-security")).unwrap();
        assert!(has_clone(&config, &record));

        // One of several candidates is enough.
        record.repo = Some("auto-upgrade-helper".into());
        record.candidates = vec!["auto-upgrade-helper".into(), "openembedded-core".into()];
        assert!(!has_clone(&config, &record));
        std::fs::create_dir_all(dir.path().join("cache/openembedded-core")).unwrap();
        assert!(has_clone(&config, &record));
    }

    #[test]
    fn follows_renames_across_patches() {
        let mut first =
            patch("diff --git a/foo_1.0.bb b/foo_1.1.bb\ndiff --git a/foo.inc b/foo.inc\n");
        first.index = 1;
        let mut second = patch("diff --git a/foo_1.1.bb b/foo_1.2.bb\n");
        second.index = 2;
        let series = Series {
            cover: None,
            patches: vec![first, second],
        };
        let head_of = head_paths(&series);
        assert_eq!(
            head_of.get("foo_1.0.bb").map(String::as_str),
            Some("foo_1.2.bb")
        );
        assert_eq!(head_of.get("foo.inc").map(String::as_str), Some("foo.inc"));
        assert_eq!(head_of.len(), 2);
    }

    #[test]
    fn pairs_a_rewritten_recipe_upgrade() {
        let mut p = patch(
            "diff --git a/r/ck/ck_0.4.6.bb b/r/ck/ck_0.4.6.bb\ndeleted file mode 100644\n\
             diff --git a/r/ck/ck_2.0.0.bb b/r/ck/ck_2.0.0.bb\nnew file mode 100644\n\
             diff --git a/r/ck/ck/old.patch b/r/ck/ck/old.patch\ndeleted file mode 100644\n\
             diff --git a/r/other/other_1.0.bb b/r/other/other_1.0.bb\nnew file mode 100644\n",
        );
        p.index = 1;
        let series = Series {
            cover: None,
            patches: vec![p],
        };
        assert_eq!(
            recipe_upgrades(&series),
            vec![(
                "r/ck/ck_0.4.6.bb".to_string(),
                "r/ck/ck_2.0.0.bb".to_string()
            )]
        );
        assert_eq!(
            head_paths(&series)
                .get("r/ck/ck_0.4.6.bb")
                .map(String::as_str),
            Some("r/ck/ck_2.0.0.bb")
        );
    }

    #[test]
    fn ambiguous_recipe_changes_stay_unpaired() {
        // Two versions added for one removed: which one replaced it is not
        // clear, so neither is paired.
        let p = patch(
            "diff --git a/d/foo_1.bb b/d/foo_1.bb\ndeleted file mode 100644\n\
             diff --git a/d/foo_2.bb b/d/foo_2.bb\nnew file mode 100644\n\
             diff --git a/d/foo_3.bb b/d/foo_3.bb\nnew file mode 100644\n",
        );
        let series = Series {
            cover: None,
            patches: vec![p],
        };
        assert!(recipe_upgrades(&series).is_empty());
        assert_eq!(
            recipe_key("d/foo-bar_1.2.3.bb"),
            Some(("d", "foo-bar", "bb"))
        );
        assert_eq!(recipe_key("d/foo.inc"), None);
    }

    #[test]
    fn release_follows_the_base_branch() {
        assert_eq!(release_for("refs/remotes/origin/scarthgap"), "scarthgap");
        assert_eq!(release_for("origin/master"), "latest");
        assert_eq!(release_for("HEAD"), "latest");
        assert_eq!(release_for("upstream/master~2"), "latest");
        assert_eq!(release_for("ae5cafacec8e"), "latest");
        assert_eq!(release_for("388cd4770e04~1"), "latest");
        assert_eq!(
            release_for("refs/remotes/upstream/scarthgap-next"),
            "latest"
        );
        assert_eq!(release_for("refs/heads/kirkstone"), "kirkstone");
    }
}
