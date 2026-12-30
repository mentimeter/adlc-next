//! A core that is older than the repository it runs in (contract §7.1, "A core older than the
//! repository"). A config key that this core does not know most often means that the repository
//! uses a newer adlc-next. So `doctor` and `start` name the update routes, not "remove the key".

use crate::refusal::Refusal;
use crate::release_advisories::{Advisory, Outcome, Published, Source};
use std::cmp::Ordering;
use std::path::Path;

/// The first words of a message that says ADLC is older than the repository.
const OLDER: &str = "This core is older than the repository: ";

/// The sentence that a message gains when ADLC may be older than the repository.
const MAY_BE_OLDER: &str = "This core may be older than the repository: ";

/// The crate version of this core.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How this core compares with the checkout at the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Order {
    /// ADLC is older than the checkout. The text says why.
    Older(String),
    /// ADLC is the same as the checkout, or newer.
    NotOlder,
    /// Nothing proves an order.
    Unknown,
}

/// ADLC's identity for a person: `adlc-next 0.1.0 (build commit 0123abcd)` or
/// `adlc-next 0.1.0 (no build commit)`.
pub(crate) fn identity(version: &str, commit: Option<&str>) -> String {
    match commit {
        Some(commit) => format!("adlc-next {version} (build commit {})", short(commit)),
        None => format!("adlc-next {version} (no build commit)"),
    }
}

fn short(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

/// This core's build commit. Only a branch build has one.
fn build_commit() -> Option<String> {
    crate::build_info::Build::current().map(|build| build.commit)
}

/// Compare this core with the checkout at `top`.
pub(crate) fn compare_current(top: &Path) -> Order {
    compare(top, VERSION, build_commit().as_deref())
}

/// Compare a core of `version`, built from `commit`, with the checkout at `top`.
///
/// - A build commit equal to `HEAD`, or one that `HEAD` is an ancestor of: not older.
/// - A build commit that is a strict ancestor of `HEAD`: older.
/// - Otherwise, when the checkout is the adlc-next source tree: its workspace version decides.
pub(crate) fn compare(top: &Path, version: &str, commit: Option<&str>) -> Order {
    // Inside a request, a found commit is kept for the rest of the read phase. No answer is
    // read again.
    let head = adlc_evidence::reuse_ref(top, "HEAD^{commit}", || {
        crate::git::git(top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .ok()
            .map(|out| out.trim().to_ascii_lowercase())
            .filter(|head| !head.is_empty())
            .map(Some)
            .ok_or(())
    })
    .ok()
    .flatten();
    if let (Some(commit), Some(head)) = (commit, head.as_deref()) {
        if commit.eq_ignore_ascii_case(head) {
            return Order::NotOlder;
        }
        if ancestor(top, commit, head) {
            return Order::Older(format!(
                "its build commit {} is behind HEAD {} of this checkout",
                short(commit),
                short(head)
            ));
        }
        if ancestor(top, head, commit) {
            return Order::NotOlder;
        }
    }
    let Some(checkout) = source_version(top) else {
        return Order::Unknown;
    };
    match compare_versions(version, &checkout) {
        Some(Ordering::Less) => Order::Older(format!(
            "its version {version} is below version {checkout} of this checkout"
        )),
        Some(Ordering::Greater) => Order::NotOlder,
        Some(Ordering::Equal) | None => Order::Unknown,
    }
}

/// Whether `older` is a strict ancestor of `newer`. A missing object, as in a shallow clone, is
/// not proof.
fn ancestor(top: &Path, older: &str, newer: &str) -> bool {
    if !older.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    crate::git::git_input(top, &["merge-base", "--is-ancestor", older, newer], b"")
        .is_ok_and(|out| out.status.success())
        && !older.eq_ignore_ascii_case(newer)
}

/// The workspace version of the adlc-next source tree at `top`, or `None` when `top` is another
/// repository.
pub(crate) fn source_version(top: &Path) -> Option<String> {
    let core = std::fs::read_to_string(top.join("crates/adlc/Cargo.toml")).ok()?;
    if !core
        .lines()
        .any(|line| line.replace(' ', "") == "name=\"adlc\"")
    {
        return None;
    }
    let workspace = std::fs::read_to_string(top.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in workspace.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[workspace.package]";
            continue;
        }
        if in_package
            && let Some(value) = line
                .strip_prefix("version")
                .map(str::trim_start)
                .and_then(|rest| rest.strip_prefix('='))
        {
            let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
            return parse_version(value).map(|_| value.to_owned());
        }
    }
    None
}

/// `MAJOR.MINOR.PATCH` with an optional `-pre.release` part.
fn parse_version(text: &str) -> Option<([u64; 3], Vec<&str>)> {
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, pre.split('.').collect()),
        None => (text, Vec::new()),
    };
    let mut parts = core.split('.');
    let mut numbers = [0u64; 3];
    for number in &mut numbers {
        *number = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() || pre.iter().any(|part: &&str| part.is_empty()) {
        return None;
    }
    Some((numbers, pre))
}

/// Semantic-version order of two versions. `None` when either cannot be read.
pub(crate) fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    let (left_core, left_pre) = parse_version(left)?;
    let (right_core, right_pre) = parse_version(right)?;
    Some(left_core.cmp(&right_core).then_with(|| {
        match (left_pre.is_empty(), right_pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in left_pre.iter().zip(&right_pre) {
                    let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(a), Ok(b)) => a.cmp(&b),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    };
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                left_pre.len().cmp(&right_pre.len())
            }
        }
    }))
}

/// The config key that an "unknown key" message names, such as `humanGates.promptApproval`.
pub(crate) fn unknown_key(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once("unknown key ")?;
    let token = rest.split_whitespace().next()?;
    let key = token
        .trim_matches('`')
        .trim_end_matches(['.', ',', ';', ':'])
        .trim_matches('`');
    (!key.is_empty()
        && key.len() <= 200
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'[' | b']')))
    .then_some(key)
}

/// The routes to a newer core. The agent updates ADLC itself.
pub(crate) fn update_routes(claude_code: bool) -> &'static str {
    if claude_code {
        "Update ADLC. Run adlc-next update in the shell with --yes and a release tag such as v1.2.3 or a branch such as main. It has no time limit. Or start a new session in an environment that builds from main. A cloud environment can reuse a container, so change its setup script to force a fresh build."
    } else {
        "Update ADLC. Run adlc-next update in the shell with --yes and a release tag such as v1.2.3 or a branch such as main. It has no time limit."
    }
}

/// A config refusal for a key that this core does not know becomes "this core is older than the
/// repository", with the update routes. When the checkout proves that ADLC is not older, the
/// key is a typo, and the refusal stays as it is.
pub(crate) fn explain(refusal: Refusal, top: &Path, claude_code: bool) -> Refusal {
    explain_with(
        refusal,
        compare_current(top),
        VERSION,
        build_commit().as_deref(),
        claude_code,
    )
}

pub(crate) fn explain_with(
    refusal: Refusal,
    order: Order,
    version: &str,
    commit: Option<&str>,
    claude_code: bool,
) -> Refusal {
    if refusal.code != "config" {
        return refusal;
    }
    let Some(key) = unknown_key(&refusal.message).map(str::to_owned) else {
        return refusal;
    };
    let core = identity(version, commit);
    let (message, next) = match order {
        Order::NotOlder => return refusal,
        Order::Older(why) => (
            format!(
                "{OLDER}{core}, {why}. The config uses unknown key {key}, which a newer core knows."
            ),
            format!("Do not remove the key. {}", update_routes(claude_code)),
        ),
        // Nothing proves an order, so the key may be a typo: the original message stays, with one
        // more sentence.
        Order::Unknown => (
            format!(
                "{} {MAY_BE_OLDER}{core} does not know {key}, and a newer adlc-next may. If so, do not remove the key.",
                refusal.message
            ),
            format!("{} {}", refusal.next, update_routes(claude_code)),
        ),
    };
    Refusal {
        message,
        next,
        ..refusal
    }
}

/// The `start` notice when the run base's config uses a key that this core does not know. `start`
/// does not refuse for it: the run reads the gate policy at its gates. `claude_code` only picks the
/// route text.
pub(crate) fn start_notice(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    claude_code: bool,
) -> Option<String> {
    if st.eval {
        return None;
    }
    let base = crate::signals::trusted_run_base(repo, st).ok()??;
    let error = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).err()?;
    let refusal = explain(
        Refusal::new("config", error.message, error.next),
        &repo.top,
        claude_code,
    );
    (refusal.message.starts_with(OLDER) || refusal.message.contains(MAY_BE_OLDER))
        .then(|| format!("{} {}", refusal.message, refusal.next))
}

/// The `start` notice when this core's build commit differs from the run's base. A run then checks
/// its change with a core built from another commit. Only a checkout that holds the build commit,
/// such as the adlc-next source tree, gets the notice: elsewhere the two commits are unrelated.
/// `claude_code` only picks the route text.
pub(crate) fn build_base_notice(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    claude_code: bool,
) -> Option<String> {
    if st.eval {
        return None;
    }
    let base = crate::signals::trusted_run_base(repo, st).ok()??;
    build_base_notice_with(&repo.top, build_commit().as_deref(), &base, claude_code)
}

pub(crate) fn build_base_notice_with(
    top: &Path,
    commit: Option<&str>,
    base: &str,
    claude_code: bool,
) -> Option<String> {
    let commit = commit?;
    if commit.eq_ignore_ascii_case(base) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    crate::git::git(top, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).ok()?;
    let order = if ancestor(top, commit, base) {
        "is behind"
    } else if ancestor(top, base, commit) {
        "is ahead of"
    } else {
        "has diverged from"
    };
    Some(format!(
        "This core's build commit {} {order} the run's base {}, so the run checks its change with a core built from another commit. The run still starts. {}",
        short(commit),
        short(base),
        base_route(claude_code)
    ))
}

/// The supported way to get a core built for a run's base. `start` bases a run on the newest main,
/// so the owner updates ADLC from main just before `start`. The run itself never rebuilds or
/// replaces its own core.
pub(crate) fn base_route(claude_code: bool) -> &'static str {
    if claude_code {
        "To match the base, run adlc-next update main --yes in the shell just before the next start. Or start a new session in an environment that builds from main. A cloud environment can reuse a container, so change its setup script to force a fresh build."
    } else {
        "To match the base, run adlc-next update main --yes in the shell just before the next start."
    }
}

/// How long an answer from GitHub counts, in seconds.
const CHECK_EVERY: i64 = 3600;

/// How long the run-start check waits for GitHub.
const CHECK_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The schema of the cached update check file.
const CHECK_SCHEMA: &str = "adlc.update-check/3";
/// The most changed files that the compare read keeps, and the count that GitHub returns
/// when it cuts the list.
const MAX_COMPARE_FILES: usize = 300;

/// The notice that this core is older than the newest build of its own source. `core_time` is
/// ADLC's build time in Unix seconds. `newest` is the update target of the same source, `main` for a
/// branch core or the tag of the newest release for a release core, with that build's time. Any newer
/// build gives the notice. Without either time there is none. `behind` is the count of newer commits
/// on that target, when GitHub gave it.
pub(crate) fn old_adlc_notice(
    core_time: Option<i64>,
    newest: Option<(&str, i64)>,
    behind: Option<u64>,
) -> Option<String> {
    let core = core_time?;
    let (target, time) = newest?;
    if time <= core {
        return None;
    }
    let count = match behind {
        Some(1) => " and has 1 more commit".to_string(),
        Some(n) if n > 0 => format!(" and has {n} more commits"),
        _ => String::new(),
    };
    Some(format!(
        "This core is from {}; {target} is from {}{count}. Run adlc-next update {target} --yes in the shell.",
        short_day(core)?,
        short_day(time)?
    ))
}

/// `seconds` as a short day in UTC, such as `Dec 18`.
fn short_day(seconds: i64) -> Option<String> {
    let time = jiff::Timestamp::from_second(seconds).ok()?;
    Some(
        time.to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .strftime("%b %-d")
            .to_string(),
    )
}

/// Whether the update check may run. An eval, a core with an empty `ADLC_NEXT_REPOS` and a core
/// that runs under cargo, such as a test, never ask.
pub(crate) fn check_allowed(eval: bool) -> bool {
    // An empty `ADLC_NEXT_REPOS` turns the personal state folder off, as test harnesses and
    // adapter drivers do, so the check neither writes its file nor asks GitHub.
    let state_off = std::env::var_os("ADLC_NEXT_REPOS").is_some_and(|path| path.is_empty());
    !(eval || state_off || std::env::var_os("CARGO_MANIFEST_DIR").is_some())
}

/// Whether this core is a release core: it has no build commit. Only such a core compares with
/// releases, and only such a core can be in a `bad` advisory.
fn release_core() -> bool {
    crate::build_info::Build::current().is_none()
}

/// What the update check knows: the dates of the newest build, the published releases and the
/// advisories of each source.
pub(crate) struct Check {
    dates: Dates,
    /// The published releases, newest first. Only a release core reads them. `None` when the
    /// read failed.
    pub(crate) releases: Option<Vec<Published>>,
    /// Each source of advisories, with what it gave.
    pub(crate) sources: Vec<(Source, Outcome)>,
}

impl Check {
    /// Every advisory that the sources gave.
    pub(crate) fn advisories(&self) -> Vec<Advisory> {
        self.sources
            .iter()
            .flat_map(|(_, outcome)| outcome.advisories().iter().cloned())
            .collect()
    }

    /// The notice when an advisory names this core.
    pub(crate) fn advisory_notice(&self) -> Option<String> {
        crate::release_advisories::notice(
            VERSION,
            release_core(),
            &self.advisories(),
            self.releases.as_deref(),
        )
    }
}

/// The update check that the start notices and the blocker handover use. The sources are the
/// public advisories file and the file that `.adlc/updates.json` at the run base names.
pub(crate) fn check(repo: &crate::git::Repo, st: &crate::state::RunState) -> Option<Check> {
    check_with(
        repo,
        st,
        &crate::update_settings::UpdateSettings::at_run_base(repo, st),
    )
}

/// [`check`] with the update settings that the caller read at the run base. `start` runs it
/// once, and passes the answer to each notice and to the automatic update.
pub(crate) fn check_with(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    updates: &crate::update_settings::UpdateSettings,
) -> Option<Check> {
    if !check_allowed(st.eval) {
        return None;
    }
    check_at(&repo.top, updates.advisories.clone())
}

fn check_at(top: &Path, extra: Option<Source>) -> Option<Check> {
    let core = adlc_packs::binary_version();
    let now = jiff::Timestamp::now().as_second();
    let file = crate::dashboard::repos::state_folder()?.join("update-check.json");
    let mut sources = vec![Source::public()];
    sources.extend(extra.filter(|extra| *extra != Source::public()));
    Some(run_check(&file, core, now, &sources, &GhFetch::new(top)))
}

/// The reads of the update check. A core asks GitHub; a test answers from a table.
trait Fetch {
    /// The dates of the newest build and, for a release core, the published releases.
    fn dates(&self) -> (Dates, Option<Vec<Published>>);
    /// One advisories file.
    fn source(&self, source: &Source) -> Outcome;
}

/// The reads through the person's own `gh`. Every read shares one time limit, so a check waits
/// at most `CHECK_LIMIT`.
struct GhFetch<'a> {
    top: &'a Path,
    /// The `gh` that `ADLC_NEXT_GH` names, or `None` when that value cannot be used.
    explicit: Option<Option<std::path::PathBuf>>,
    deadline: std::time::Instant,
}

impl<'a> GhFetch<'a> {
    fn new(top: &'a Path) -> Self {
        Self {
            top,
            explicit: crate::github_token::explicit_gh().ok(),
            deadline: adlc_base::clock::now() + CHECK_LIMIT,
        }
    }
}

impl Fetch for GhFetch<'_> {
    fn dates(&self) -> (Dates, Option<Vec<Published>>) {
        match &self.explicit {
            Some(explicit) => fetch_dates(self.top, explicit.as_deref(), self.deadline),
            None => (Dates::none(), None),
        }
    }

    fn source(&self, source: &Source) -> Outcome {
        let Some(explicit) = &self.explicit else {
            return Outcome::Unreadable;
        };
        crate::named_issue::gh_api_raw(
            self.top,
            explicit.as_deref(),
            &source.api_path(),
            self.deadline,
        )
        .map_or(Outcome::Unreadable, |bytes| {
            crate::release_advisories::parse(&bytes)
        })
    }
}

/// The most extra sources that the check file keeps, besides the public one.
const MAX_EXTRA_SOURCES: usize = 8;

/// Run the check: each part that the file at `file` does not hold fresh is read again, and the
/// file is written when anything was read. A failed read is kept too, so the next check does
/// not wait for GitHub again within the hour.
fn run_check(file: &Path, core: &str, now: i64, sources: &[Source], fetch: &dyn Fetch) -> Check {
    let cached = read_check(file, core, now);
    let mut changed = false;
    let (dates_at, dates, releases) = match cached.dates {
        Some(found) => found,
        None => {
            changed = true;
            let (dates, releases) = fetch.dates();
            (now, dates, releases)
        }
    };
    let mut kept = cached.sources;
    let mut read = Vec::new();
    for source in sources {
        let key = source.key();
        let outcome = match kept.get(&key) {
            Some((_, outcome)) => outcome.clone(),
            None => {
                changed = true;
                let outcome = fetch.source(source);
                kept.insert(key, (now, outcome.clone()));
                outcome
            }
        };
        read.push((source.clone(), outcome));
    }
    if changed {
        // Keep the public file and the newest reads of other files.
        let public = Source::public().key();
        let mut extra: Vec<(String, i64)> = kept
            .iter()
            .filter(|(key, _)| **key != public)
            .map(|(key, (at, _))| (key.clone(), *at))
            .collect();
        extra.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
        for (key, _) in extra.into_iter().skip(MAX_EXTRA_SOURCES) {
            kept.remove(&key);
        }
        write_check(file, core, dates_at, &dates, releases.as_deref(), &kept);
    }
    Check {
        dates,
        releases,
        sources: read,
    }
}

/// The `start` notice when an advisory names this core (§7.1, "Advisories"). The run still
/// starts. Any failure gives no notice.
pub(crate) fn advisory_start_notice(check: &Check) -> Option<String> {
    check.advisory_notice()
}

/// Doctor's `advisories` lines: the notice when an advisory names this core, and a line for each
/// source that a repository names and that cannot be read, or that has a newer format. Doctor
/// reads `.adlc/updates.json` from the default branch, or from `HEAD` without one.
pub(crate) fn advisory_doctor_lines(top: &Path) -> Vec<String> {
    if !check_allowed(crate::eval::process_env().is_some()) {
        return Vec::new();
    }
    let extra = crate::update_settings::UpdateSettings::for_doctor(top).advisories;
    let Some(check) = check_at(top, extra) else {
        return Vec::new();
    };
    let sources: Vec<(Source, &Outcome)> = check
        .sources
        .iter()
        .map(|(source, outcome)| (source.clone(), outcome))
        .collect();
    let mut lines = crate::release_advisories::doctor_source_lines(&sources);
    if let Some(notice) = check.advisory_notice() {
        lines.insert(0, format!("advisories: warning: {notice}"));
    }
    lines
}

/// The first line of the notes of release `tag`, as the last update check kept it, at any age.
pub(crate) fn release_notes(tag: &str) -> Option<String> {
    let file = crate::dashboard::repos::state_folder()?.join("update-check.json");
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    value["releases"]
        .as_array()?
        .iter()
        .find(|release| release["tag"].as_str() == Some(tag))
        .and_then(|release| release["notes"].as_str())
        .and_then(crate::release_advisories::first_line)
}

/// The `start` notice when a newer build of this core's own source exists. The run still starts.
/// GitHub is asked at most once an hour on this computer; any failure gives no notice. An eval run,
/// a core with an empty `ADLC_NEXT_REPOS` and a core that runs under cargo, such as a test, never
/// ask.
pub(crate) fn old_adlc_start_notice(check: &Check) -> Option<String> {
    let dates = &check.dates;
    old_adlc_notice(
        dates.core_time,
        dates
            .newest
            .as_ref()
            .map(|(target, time)| (target.as_str(), *time)),
        dates.behind,
    )
}

/// The notice that a blocker handover adds when this core is behind its own source. It also
/// names a newer commit that changes the module that refused, when the cached compare read
/// knows the changed files. Only the blocker report handover shows this notice.
pub(crate) fn old_adlc_blocker_notice(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
    step: &str,
    code: Option<&str>,
) -> Option<String> {
    let dates = check(repo, st)?.dates;
    let notice = old_adlc_notice(
        dates.core_time,
        dates
            .newest
            .as_ref()
            .map(|(target, time)| (target.as_str(), *time)),
        dates.behind,
    )?;
    Some(
        match changed_module_line(step, code, dates.files.as_deref()) {
            Some(line) => format!("{notice} {line}"),
            None => notice,
        },
    )
}

/// The dates that the check compares, and the compare read of the commits behind.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Dates {
    core_time: Option<i64>,
    newest: Option<(String, i64)>,
    behind: Option<u64>,
    /// The files that the newer commits changed. `None` when the read failed or the list was
    /// cut, so ADLC cannot say which module changed.
    files: Option<Vec<String>>,
}

impl Dates {
    fn none() -> Self {
        Self {
            core_time: None,
            newest: None,
            behind: None,
            files: None,
        }
    }
}

/// What the check file holds for this core, fresh reads only.
#[derive(Default)]
struct Cached {
    /// The time of the dates read, the dates and the releases.
    dates: Option<(i64, Dates, Option<Vec<Published>>)>,
    /// Each source by key: the time of its read and what it gave.
    sources: std::collections::BTreeMap<String, (i64, Outcome)>,
}

/// Whether a read at `checked` still counts at `now`.
fn fresh(now: i64, checked: i64) -> bool {
    (0..CHECK_EVERY).contains(&now.saturating_sub(checked))
}

fn read_check(file: &Path, core: &str, now: i64) -> Cached {
    let Some(value) = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    else {
        return Cached::default();
    };
    let recorded = value
        .get("adlc")
        .or_else(|| value.get("core"))
        .and_then(serde_json::Value::as_str);
    if value["schema"].as_str() != Some(CHECK_SCHEMA) || recorded != Some(core) {
        return Cached::default();
    }
    let dates = value["checkedAt"]
        .as_i64()
        .filter(|checked| fresh(now, *checked))
        .map(|checked| {
            let newest = match (value["target"].as_str(), value["newest"].as_i64()) {
                (Some(target), Some(time)) => Some((target.to_owned(), time)),
                _ => None,
            };
            let files = value["files"].as_array().map(|list| {
                list.iter()
                    .filter_map(|file| file.as_str().map(str::to_owned))
                    .collect()
            });
            let releases = value["releases"].as_array().map(|list| {
                list.iter()
                    .filter_map(|release| {
                        let tag = release["tag"]
                            .as_str()
                            .filter(|tag| crate::update::is_release_tag(tag))?;
                        Some(Published {
                            tag: tag.to_owned(),
                            version: tag[1..].to_owned(),
                            published: release["published"].as_i64(),
                            notes: release["notes"]
                                .as_str()
                                .and_then(crate::release_advisories::first_line),
                        })
                    })
                    .collect()
            });
            (
                checked,
                Dates {
                    core_time: value
                        .get("adlcTime")
                        .or_else(|| value.get("coreTime"))
                        .and_then(serde_json::Value::as_i64),
                    newest,
                    behind: value["behind"].as_u64(),
                    files,
                },
                releases,
            )
        });
    let sources = value["sources"]
        .as_object()
        .map(|sources| {
            sources
                .iter()
                .filter_map(|(key, entry)| {
                    let checked = entry["checkedAt"]
                        .as_i64()
                        .filter(|checked| fresh(now, *checked))?;
                    Some((key.clone(), (checked, Outcome::from_json(entry)?)))
                })
                .collect()
        })
        .unwrap_or_default();
    Cached { dates, sources }
}

fn write_check(
    file: &Path,
    core: &str,
    checked: i64,
    dates: &Dates,
    releases: Option<&[Published]>,
    sources: &std::collections::BTreeMap<String, (i64, Outcome)>,
) {
    let sources: serde_json::Map<String, serde_json::Value> = sources
        .iter()
        .map(|(key, (at, outcome))| {
            let mut entry = outcome.to_json();
            entry["checkedAt"] = serde_json::json!(at);
            (key.clone(), entry)
        })
        .collect();
    let value = serde_json::json!({
        "schema": CHECK_SCHEMA,
        "adlc": core,
        "checkedAt": checked,
        "adlcTime": dates.core_time,
        "target": dates.newest.as_ref().map(|(target, _)| target),
        "newest": dates.newest.as_ref().map(|(_, time)| time),
        "behind": dates.behind,
        "files": dates.files,
        "releases": releases.map(|list| {
            list.iter()
                .map(|release| serde_json::json!({"tag": release.tag, "published": release.published, "notes": release.notes}))
                .collect::<Vec<_>>()
        }),
        "sources": sources,
    });
    if let Some(folder) = file.parent()
        && std::fs::create_dir_all(folder).is_ok()
    {
        let _ = adlc_evidence::write_atomic(file, value.to_string().as_bytes());
    }
}

/// The answer of the compare read: the count of newer commits and the files that they changed.
#[derive(serde::Deserialize)]
struct Compare {
    ahead_by: Option<u64>,
    total_commits: Option<u64>,
    files: Option<Vec<serde_json::Value>>,
}

/// Read the commits between `base` and `head`, and the files that they change. Any failure
/// returns no count and no files.
fn compare_commits(
    top: &Path,
    explicit: Option<&Path>,
    repository: &str,
    base: &str,
    head: &str,
    deadline: std::time::Instant,
) -> (Option<u64>, Option<Vec<String>>) {
    let path = format!("repos/{repository}/compare/{base}...{head}");
    let filter = "{behind: .ahead_by, total: .total_commits, files: [.files[]?.filename]}";
    let Some(bytes) = crate::named_issue::gh_api_jq(top, explicit, &path, filter, deadline).ok()
    else {
        return (None, None);
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return (None, None);
    };
    // The filter returns an object with the three fields; read the same names.
    let compare = Compare {
        ahead_by: value["behind"].as_u64(),
        total_commits: value["total"].as_u64(),
        files: value["files"].as_array().cloned(),
    };
    let behind = compare.ahead_by.filter(|n| *n > 0);
    let files = compare.files.and_then(|list| {
        if list.len() >= MAX_COMPARE_FILES
            || compare
                .total_commits
                .is_some_and(|total| total > behind.unwrap_or(0))
        {
            return None;
        }
        let files: Vec<String> = list
            .into_iter()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .filter(|file| {
                !file.is_empty()
                    && file.len() <= 400
                    && !file.chars().any(|c| c.is_control() || c == '`')
            })
            .collect();
        (!files.is_empty()).then_some(files)
    });
    (behind, files)
}

/// Ask GitHub for the newest build of ADLC's own source, and for ADLC's own date when the
/// build does not hold it. A branch core compares with main. A release core, which has no build
/// commit, compares with the newest release, and keeps the list of published releases.
fn fetch_dates(
    top: &Path,
    explicit: Option<&Path>,
    deadline: std::time::Instant,
) -> (Dates, Option<Vec<Published>>) {
    let get = |path: &str| crate::named_issue::gh_api(top, explicit, path, deadline).ok();
    let repository = crate::build_info::REPOSITORY;
    match crate::build_info::Build::current() {
        Some(build) => {
            let Some(core_time) = build.time else {
                return (Dates::none(), None);
            };
            let newest = get(&format!("repos/{repository}/branches/main"))
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|value| {
                    value["commit"]["commit"]["committer"]["date"]
                        .as_str()?
                        .parse::<jiff::Timestamp>()
                        .ok()
                })
                .map(|time| ("main".to_owned(), time.as_second()));
            let (behind, files) = match &newest {
                Some((target, time)) if *time > core_time => {
                    compare_commits(top, explicit, repository, &build.commit, target, deadline)
                }
                _ => (None, None),
            };
            (
                Dates {
                    core_time: Some(core_time),
                    newest,
                    behind,
                    files,
                },
                None,
            )
        }
        None => {
            let bytes = get(&format!("repos/{repository}/releases?per_page=20"));
            let read = bytes.as_deref().and_then(crate::update::releases_from_json);
            // The first line of each release's notes, for the notice after an automatic update.
            let notes: std::collections::BTreeMap<String, String> = bytes
                .as_deref()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|release| {
                    Some((
                        release["tag_name"].as_str()?.to_owned(),
                        crate::release_advisories::first_line(release["body"].as_str()?)?,
                    ))
                })
                .collect();
            let releases = read.clone().unwrap_or_default();
            let tag = format!("v{VERSION}");
            let core_time = releases
                .iter()
                .find(|release| release.tag == tag)
                .and_then(|release| release.published);
            let newest = releases
                .first()
                .and_then(|release| Some((release.tag.clone(), release.published?)));
            let (behind, files) = match (&newest, core_time) {
                (Some((target, time)), Some(core)) if *time > core => {
                    compare_commits(top, explicit, repository, &tag, target, deadline)
                }
                _ => (None, None),
            };
            (
                Dates {
                    core_time,
                    newest,
                    behind,
                    files,
                },
                read.map(|list| {
                    list.into_iter()
                        .map(|release| Published {
                            notes: notes.get(&release.tag).cloned(),
                            tag: release.tag,
                            version: release.version,
                            published: release.published,
                        })
                        .collect()
                }),
            )
        }
    }
}

/// The step or refusal code paths of the adlc-next source tree. A newer commit in one of
/// them can change the module that refused.
const STEP_SOURCES: &[(&str, &[&str])] = &[
    (
        "plan",
        &[
            "crates/adlc/src/planning.rs",
            "crates/adlc/src/plan_",
            "crates/adlc-ticket/",
        ],
    ),
    (
        "questions",
        &[
            "crates/adlc/src/planning.rs",
            "crates/adlc/src/plan_",
            "crates/adlc-ticket/",
        ],
    ),
    (
        "plan-approval",
        &[
            "crates/adlc/src/planning.rs",
            "crates/adlc/src/plan_",
            "crates/adlc-ticket/",
        ],
    ),
    (
        "premortem",
        &[
            "crates/adlc/src/premortem_step.rs",
            "crates/adlc/src/premortem",
        ],
    ),
    (
        "test-first",
        &[
            "crates/adlc/src/build_steps.rs",
            "crates/adlc/src/test_report.rs",
            "crates/adlc-packs/",
        ],
    ),
    (
        "build",
        &[
            "crates/adlc/src/build_steps.rs",
            "crates/adlc/src/test_report.rs",
            "crates/adlc-packs/",
        ],
    ),
    (
        "static-checks",
        &[
            "crates/adlc/src/build_steps.rs",
            "crates/adlc/src/test_report.rs",
            "crates/adlc-packs/",
            "crates/adlc-lint/",
        ],
    ),
    (
        "removal-check",
        &["crates/adlc/src/removal_step", "crates/adlc-signals/"],
    ),
    (
        "advisory-check",
        &[
            "crates/adlc/src/advisory_step.rs",
            "crates/adlc/src/advisories/",
        ],
    ),
    (
        "mutation",
        &[
            "crates/adlc/src/build_steps.rs",
            "crates/adlc-packs/src/mutation",
            "crates/adlc-mutator/",
        ],
    ),
    (
        "review",
        &[
            "crates/adlc-review/",
            "crates/adlc/src/review_step.rs",
            "crates/adlc/src/review_revert.rs",
        ],
    ),
    (
        "second-opinion",
        &[
            "crates/adlc-review/",
            "crates/adlc/src/second_opinion_step.rs",
        ],
    ),
    (
        "pull-request",
        &["crates/adlc/src/pull_request_step", "crates/adlc-gate/"],
    ),
];

/// The refusal code prefix paths. The table key `p` matches the code `p` or a code that
/// starts with `p-`.
const CODE_SOURCES: &[(&str, &[&str])] = &[
    (
        "evidence",
        &["crates/adlc-evidence/", "crates/adlc/src/statements.rs"],
    ),
    ("run-record", &["crates/adlc/src/run_record.rs"]),
    ("review-state", &["crates/adlc-review/"]),
    (
        "signals",
        &["crates/adlc-signals/", "crates/adlc/src/signals"],
    ),
    ("signing", &["crates/adlc/src/signing.rs"]),
    ("mutant-leftover", &["crates/adlc/src/mutant_leftover.rs"]),
    ("test-command", &["crates/adlc/src/test_command.rs"]),
    (
        "config",
        &["crates/adlc-gate/src/policy.rs", "crates/adlc-models/"],
    ),
];

/// The line that the blocker handover adds when a newer commit changes the module that
/// refused. `None` when the step and the refusal code are unknown, when the compare read is
/// missing or cut, or when no changed file matches the module.
pub(crate) fn changed_module_line(
    step: &str,
    code: Option<&str>,
    files: Option<&[String]>,
) -> Option<String> {
    let files = files?;
    let code_paths = code.and_then(|code| {
        CODE_SOURCES.iter().find_map(|(prefix, paths)| {
            (*prefix == code || code.starts_with(&format!("{prefix}-"))).then_some(*paths)
        })
    });
    let step_paths = STEP_SOURCES
        .iter()
        .find_map(|(id, paths)| (*id == step).then_some(*paths));
    let (prefixes, by_code) = match (code_paths, step_paths) {
        (Some(paths), _) => (paths, true),
        (None, Some(paths)) => (paths, false),
        (None, None) => return None,
    };
    let mut changed: Vec<&str> = files
        .iter()
        .filter(|file| prefixes.iter().any(|prefix| file.starts_with(prefix)))
        .map(String::as_str)
        .collect();
    changed.sort();
    let file = changed.first()?;
    let what = if by_code {
        "this refusal".to_owned()
    } else {
        format!("step `{step}`")
    };
    Some(format!(
        "A newer commit changes `{file}`, which handles {what}. The update may remove this blocker."
    ))
}

/// Doctor's `core` line when the checkout proves that this core is older.
pub(crate) fn doctor_line(top: &Path, claude_code: bool) -> Option<String> {
    match compare_current(top) {
        Order::Older(why) => Some(format!(
            "core: older than the repository: {}, {why}. Fix: {}",
            identity(VERSION, build_commit().as_deref()),
            update_routes(claude_code)
        )),
        Order::NotOlder | Order::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_key_reads_each_message_form() {
        for (message, key) in [
            (
                ".adlc/config.json or the policy file: unknown key humanGates.promptApproval. Remove it; use only level.",
                Some("humanGates.promptApproval"),
            ),
            (
                "remove unknown key models.rolez; allowed keys are roles.",
                Some("models.rolez"),
            ),
            (
                "pack.json has unknown key `lowerFloor`.",
                Some("lowerFloor"),
            ),
            ("unknown key $(touch x).", None),
            ("no key here", None),
        ] {
            assert_eq!(unknown_key(message), key, "{message}");
        }
    }

    #[test]
    fn versions_order_by_semantic_version() {
        for (left, right, order) in [
            ("0.1.0-alpha.6", "0.1.0-alpha.10", Ordering::Less),
            ("0.1.0-alpha.6", "0.1.0", Ordering::Less),
            ("0.2.0", "0.1.9", Ordering::Greater),
            ("1.0.0", "1.0.0", Ordering::Equal),
            ("0.1.0-alpha", "0.1.0-alpha.1", Ordering::Less),
            ("0.1.0-alpha.1", "0.1.0-beta", Ordering::Less),
        ] {
            assert_eq!(compare_versions(left, right), Some(order), "{left} {right}");
        }
        assert_eq!(compare_versions("1.0", "1.0.0"), None);
        assert_eq!(compare_versions("1.0.0-", "1.0.0"), None);
    }

    fn commit(dir: &Path, message: &str) -> String {
        let git = |args: &[&str]| crate::testutil::git(dir, args).unwrap();
        git(&["commit", "--allow-empty", "-q", "-m", message]);
        git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    #[test]
    fn start_reports_a_build_commit_that_differs_from_the_run_base() {
        let scratch = crate::testutil::temp_repo("stale-core-build-base");
        let dir: &Path = &scratch;
        let first = commit(dir, "first");
        let second = commit(dir, "second");
        // The same commit, in any case: no notice.
        assert_eq!(
            build_base_notice_with(dir, Some(&second), &second, false),
            None
        );
        assert_eq!(
            build_base_notice_with(dir, Some(&second.to_ascii_uppercase()), &second, false),
            None
        );
        // A core without a build commit, or one that the checkout does not hold: no notice.
        assert_eq!(build_base_notice_with(dir, None, &second, false), None);
        let unknown = "f".repeat(40);
        assert_eq!(
            build_base_notice_with(dir, Some(&unknown), &second, false),
            None
        );

        let behind = build_base_notice_with(dir, Some(&first), &second, false).unwrap();
        assert!(
            behind.starts_with(&format!(
                "This core's build commit {} is behind the run's base {}, so the run checks its change with a core built from another commit. The run still starts. ",
                &first[..8],
                &second[..8]
            )),
            "{behind}"
        );
        // The notice ends with one sentence that names the supported way to a core built for the base.
        assert!(
            behind.ends_with(
                "To match the base, run adlc-next update main --yes in the shell just before the next start."
            ),
            "{behind}"
        );
        assert!(
            !behind.contains("Run adlc-next update in the shell"),
            "{behind}"
        );
        assert!(!behind.contains("release tag"), "{behind}");

        let ahead = build_base_notice_with(dir, Some(&second), &first, true).unwrap();
        assert!(ahead.contains(&format!(
            "build commit {} is ahead of the run's base {}",
            &second[..8],
            &first[..8]
        )));
        // Under Claude Code, only routes that exist there.
        assert!(ahead.contains("start a new session in an environment that builds from main"));
        assert!(!ahead.contains("update-core"), "{ahead}");

        crate::testutil::git(dir, &["checkout", "-q", "-b", "side", &first]).unwrap();
        let side = commit(dir, "side");
        let diverged = build_base_notice_with(dir, Some(&side), &second, false).unwrap();
        assert!(
            diverged.contains("has diverged from the run's base"),
            "{diverged}"
        );
    }

    #[test]
    fn the_build_commit_and_the_source_version_order_the_core() {
        let scratch = crate::testutil::temp_repo("stale-core-compare");
        let dir: &Path = &scratch;
        let first = commit(dir, "first");
        let second = commit(dir, "second");
        assert!(
            matches!(compare(dir, "0.1.0", Some(&first)), Order::Older(why) if why.contains("is behind HEAD"))
        );
        assert_eq!(compare(dir, "0.1.0", Some(&second)), Order::NotOlder);
        // Another repository without a build commit proves nothing.
        assert_eq!(compare(dir, "0.1.0", None), Order::Unknown);
        assert_eq!(
            compare(
                dir,
                "0.1.0",
                Some("ffffffffffffffffffffffffffffffffffffffff")
            ),
            Order::Unknown
        );

        // The adlc-next source tree: its workspace version decides.
        std::fs::create_dir_all(dir.join("crates/adlc")).unwrap();
        std::fs::write(
            dir.join("crates/adlc/Cargo.toml"),
            "[package]\nname = \"adlc\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.1.0-alpha.7\"\n",
        )
        .unwrap();
        assert_eq!(source_version(dir).as_deref(), Some("0.1.0-alpha.7"));
        assert!(
            matches!(compare(dir, "0.1.0-alpha.6", None), Order::Older(why) if why.contains("below version 0.1.0-alpha.7"))
        );
        assert_eq!(compare(dir, "0.1.0-alpha.7", None), Order::Unknown);
        assert_eq!(compare(dir, "0.1.0", None), Order::NotOlder);
        // The build commit wins over the version.
        assert_eq!(
            compare(dir, "0.1.0-alpha.6", Some(&second)),
            Order::NotOlder
        );
    }

    // `old_adlc_notice(core_time, newest)`: ADLC's build time, and the update target of its
    // own source with that target's time, both in Unix seconds. The target is `main` for a
    // branch core and the newest release's tag for a release core. Dates show in UTC.
    type Words = Option<&'static [&'static str]>;
    type Newest = Option<(&'static str, i64)>;
    const DEC_18: i64 = 1_797_595_200;
    const DEC_21: i64 = 1_797_854_400;

    type NoticeCase = (i64, (&'static str, i64), Option<u64>, Words);

    #[test]
    fn old_adlc_notice_names_dates_and_route() {
        // (core time, newest target and time, count behind, words of the notice or no notice)
        let cases: [NoticeCase; 8] = [
            (
                DEC_18,
                ("main", DEC_21),
                Some(12),
                Some(&[
                    "This core is from Dec 18",
                    "main is from Dec 21 and has 12 more commits",
                    "adlc-next update main --yes",
                ]),
            ),
            (
                DEC_18,
                ("v0.2.0", DEC_21),
                Some(1),
                Some(&[
                    "This core is from Dec 18",
                    "v0.2.0 is from Dec 21 and has 1 more commit",
                    "adlc-next update v0.2.0 --yes",
                ]),
            ),
            (
                DEC_18,
                ("v0.2.0", DEC_21),
                None,
                Some(&[
                    "This core is from Dec 18",
                    "v0.2.0 is from Dec 21.",
                    "adlc-next update v0.2.0 --yes",
                ]),
            ),
            (
                DEC_18,
                ("main", DEC_21),
                Some(0),
                Some(&["main is from Dec 21."]),
            ),
            // Any newer build counts, however small the margin.
            (
                DEC_21,
                ("main", DEC_21 + 1),
                None,
                Some(&["This core is from Dec 21", "main is from Dec 21"]),
            ),
            (DEC_21, ("main", DEC_21), None, None),
            (DEC_21, ("v0.2.0", DEC_21), None, None),
            // A core from after the newest build of its source is not old.
            (DEC_21, ("main", DEC_18), None, None),
        ];
        for (core, (target, newest), behind, words) in cases {
            let got = old_adlc_notice(Some(core), Some((target, newest)), behind);
            match words {
                Some(words) => {
                    let notice = got.unwrap_or_else(|| panic!("{core} {target} {newest}"));
                    for word in words {
                        assert!(notice.contains(word), "{word}: {notice}");
                    }
                    assert!(!notice.contains('\n'), "{notice}");
                }
                None => assert_eq!(got, None, "{core} {target} {newest}"),
            }
        }
    }

    #[test]
    fn old_adlc_notice_is_silent_without_dates() {
        // (core time, newest target and time)
        let cases: [(Option<i64>, Newest); 4] = [
            // A core without a known date, such as a local build.
            (None, Some(("main", DEC_21))),
            (None, Some(("v0.2.0", DEC_21))),
            // No answer from GitHub: no network, no `gh`, or a slow reply.
            (Some(DEC_18), None),
            (None, None),
        ];
        for (core, newest) in cases {
            assert_eq!(
                old_adlc_notice(core, newest, None),
                None,
                "{core:?} {newest:?}"
            );
        }
    }

    /// A check that answers from fixed values and counts its reads.
    struct Table {
        dates: std::cell::Cell<u32>,
        sources: std::cell::RefCell<Vec<String>>,
        outcome: Outcome,
    }

    impl Fetch for Table {
        fn dates(&self) -> (Dates, Option<Vec<Published>>) {
            self.dates.set(self.dates.get() + 1);
            (
                Dates {
                    newest: Some(("v0.2.0".into(), DEC_21)),
                    ..Dates::none()
                },
                Some(vec![Published {
                    tag: "v0.2.0".into(),
                    version: "0.2.0".into(),
                    published: Some(DEC_21),
                    notes: Some("Faster review.".into()),
                }]),
            )
        }

        fn source(&self, source: &Source) -> Outcome {
            self.sources.borrow_mut().push(source.key());
            self.outcome.clone()
        }
    }

    /// The check file keeps each read for an hour, a failed read included, so a check within
    /// the hour asks GitHub nothing.
    #[test]
    fn the_check_file_keeps_each_read_for_an_hour() {
        let scratch = crate::testutil::temp_dir("update-check-cache");
        let file = scratch.join("update-check.json");
        let public = Source::public();
        let extra = Source::named("example-org/example-private", "a.json").unwrap();
        let other = Source::named("example-org/example-other", "a.json").unwrap();
        let advisory = crate::release_advisories::parse(
            br#"{"schema":"adlc.advisories/1","advisories":[{"id":"m","kind":"minimum","version":"9.0.0","summary":"S."}]}"#,
        );
        // (name, core, time, sources, what the reads give, dates read, sources read)
        type Row<'a> = (
            &'a str,
            &'a str,
            i64,
            Vec<Source>,
            Outcome,
            u32,
            Vec<Source>,
        );
        let rows: Vec<Row> = vec![
            (
                "an empty file reads everything",
                "0.1.0+a",
                DEC_18,
                vec![public.clone(), extra.clone()],
                advisory.clone(),
                1,
                vec![public.clone(), extra.clone()],
            ),
            (
                "within the hour nothing",
                "0.1.0+a",
                DEC_18 + 3599,
                vec![public.clone(), extra.clone()],
                Outcome::Read(vec![]),
                0,
                vec![],
            ),
            (
                "another repository's file only that file",
                "0.1.0+a",
                DEC_18 + 10,
                vec![public.clone(), other.clone()],
                Outcome::Unreadable,
                0,
                vec![other.clone()],
            ),
            (
                "a failed read counts for the hour",
                "0.1.0+a",
                DEC_18 + 20,
                vec![public.clone(), other.clone()],
                Outcome::Read(vec![]),
                0,
                vec![],
            ),
            (
                "after the hour everything again",
                "0.1.0+a",
                DEC_18 + 3600,
                vec![public.clone()],
                Outcome::Read(vec![]),
                1,
                vec![public.clone()],
            ),
            (
                "another core everything again",
                "0.2.0+b",
                DEC_18 + 3601,
                vec![public.clone()],
                Outcome::Read(vec![]),
                1,
                vec![public.clone()],
            ),
        ];
        for (name, core, now, sources, outcome, dates, read) in rows {
            let table = Table {
                dates: std::cell::Cell::new(0),
                sources: std::cell::RefCell::new(Vec::new()),
                outcome,
            };
            let check = run_check(&file, core, now, &sources, &table);
            assert_eq!(table.dates.get(), dates, "{name}");
            let keys: Vec<String> = read.iter().map(Source::key).collect();
            assert_eq!(*table.sources.borrow(), keys, "{name}");
            assert_eq!(check.sources.len(), sources.len(), "{name}");
            // The releases and their notes come from the read or from the file.
            let releases = check.releases.unwrap_or_default();
            assert_eq!(releases.len(), 1, "{name}");
            assert_eq!(
                releases[0].notes.as_deref(),
                Some("Faster review."),
                "{name}"
            );
        }
        // The first read's advisories came back from the file within the hour.
        let table = Table {
            dates: std::cell::Cell::new(0),
            sources: std::cell::RefCell::new(Vec::new()),
            outcome: Outcome::Unreadable,
        };
        std::fs::remove_file(&file).unwrap();
        run_check(
            &file,
            "0.1.0+a",
            DEC_18,
            std::slice::from_ref(&extra),
            &Table {
                outcome: advisory,
                ..table
            },
        );
        let table = Table {
            dates: std::cell::Cell::new(0),
            sources: std::cell::RefCell::new(Vec::new()),
            outcome: Outcome::Unreadable,
        };
        let check = run_check(&file, "0.1.0+a", DEC_18 + 1, &[extra], &table);
        assert_eq!(check.advisories().len(), 1);
        assert!(table.sources.borrow().is_empty());
        // A file of the older schema is read again.
        std::fs::write(
            &file,
            r#"{"schema":"adlc.update-check/2","adlc":"0.1.0+a","checkedAt":1797595200}"#,
        )
        .unwrap();
        run_check(
            &file,
            "0.1.0+a",
            DEC_18 + 2,
            std::slice::from_ref(&public),
            &table,
        );
        assert_eq!(table.dates.get(), 1);
        // A read time that no clock gives is read again, without an overflow.
        std::fs::write(
            &file,
            format!(
                r#"{{"schema":"{CHECK_SCHEMA}","adlc":"0.1.0+a","checkedAt":{},"sources":{{"{}":{{"state":"unreadable","checkedAt":{}}}}}}}"#,
                i64::MIN,
                public.key(),
                i64::MIN
            ),
        )
        .unwrap();
        run_check(&file, "0.1.0+a", DEC_18 + 3, &[public], &table);
        assert_eq!(table.dates.get(), 2);
    }

    /// The changed-module line: a matching file gives a line, an unknown step or code, a
    /// truncated file list and a non-matching file give none.
    #[test]
    fn changed_module_line_matches_the_step_or_refusal_code() {
        let files = vec![
            "crates/adlc-review/src/step.rs".to_string(),
            "crates/adlc/src/run_record.rs".to_string(),
            "README.md".to_string(),
        ];
        let other = vec!["README.md".to_string()];
        type ModuleCase<'a> = (
            &'a str,
            &'a str,
            Option<&'a str>,
            Option<&'a [String]>,
            bool,
        );
        let rows: [ModuleCase; 5] = [
            ("review step", "review", None, Some(files.as_slice()), true),
            (
                "run-record code",
                "review",
                Some("run-record-forged"),
                Some(files.as_slice()),
                true,
            ),
            (
                "unknown step and code",
                "stub-one",
                Some("not-ready"),
                Some(files.as_slice()),
                false,
            ),
            ("truncated files", "review", None, None, false),
            (
                "no matching file",
                "review",
                None,
                Some(other.as_slice()),
                false,
            ),
        ];
        for (name, step, code, files, expected) in rows {
            let got = changed_module_line(step, code, files);
            assert_eq!(got.is_some(), expected, "{name}: {got:?}");
        }
    }
}
