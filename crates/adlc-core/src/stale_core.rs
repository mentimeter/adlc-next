//! A core that is older than the repository it runs in (contract §7.1, "A core older than the
//! repository"). A config key that this core does not know most often means that the repository
//! uses a newer adlc-next. So `doctor` and `start` name the update routes, not "remove the key".

use crate::refusal::Refusal;
use std::cmp::Ordering;
use std::path::Path;

/// The first words of a message that says the core is older than the repository.
const OLDER: &str = "This core is older than the repository: ";

/// The sentence that a message gains when the core may be older than the repository.
const MAY_BE_OLDER: &str = "This core may be older than the repository: ";

/// The crate version of this core.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How this core compares with the checkout at the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Order {
    /// The core is older than the checkout. The text says why.
    Older(String),
    /// The core is the same as the checkout, or newer.
    NotOlder,
    /// Nothing proves an order.
    Unknown,
}

/// The core's identity for a person: `adlc-next 0.1.0 (build commit 0123abcd)` or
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
    let core = std::fs::read_to_string(top.join("crates/adlc-core/Cargo.toml")).ok()?;
    if !core
        .lines()
        .any(|line| line.replace(' ', "") == "name=\"adlc-core\"")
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

/// The routes to a newer core. The agent updates the core itself.
pub(crate) fn update_routes(claude_code: bool) -> &'static str {
    if claude_code {
        "Update the core. Run adlc-next update in the shell with --yes and a release tag such as v1.2.3 or a branch such as main. It has no time limit. Or start a new session in an environment that builds from main. A cloud environment can reuse a container, so change its setup script to force a fresh build."
    } else {
        "Update the core. Run adlc-next update in the shell with --yes and a release tag such as v1.2.3 or a branch such as main. It has no time limit."
    }
}

/// A config refusal for a key that this core does not know becomes "this core is older than the
/// repository", with the update routes. When the checkout proves that the core is not older, the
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
/// so the owner updates the core from main just before `start`. The run itself never rebuilds or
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

/// The notice that this core is older than the newest build of its own source. `core_time` is the
/// core's build time in Unix seconds. `newest` is the update target of the same source, `main` for a
/// branch core or the tag of the newest release for a release core, with that build's time. Any newer
/// build gives the notice. Without either time there is none.
pub(crate) fn old_core_notice(
    core_time: Option<i64>,
    newest: Option<(&str, i64)>,
) -> Option<String> {
    let core = core_time?;
    let (target, time) = newest?;
    if time <= core {
        return None;
    }
    Some(format!(
        "This core is from {}; {target} is from {}. Run adlc-next update {target} --yes in the shell.",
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

/// The `start` notice when a newer build of this core's own source exists. The run still starts.
/// GitHub is asked at most once an hour on this computer; any failure gives no notice. An eval run,
/// a core with an empty `ADLC_NEXT_REPOS` and a core that runs under cargo, such as a test, never
/// ask.
pub(crate) fn old_core_start_notice(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
) -> Option<String> {
    // An empty `ADLC_NEXT_REPOS` turns the personal state folder off, as test harnesses and
    // adapter drivers do, so the check neither writes its file nor asks GitHub.
    let state_off = std::env::var_os("ADLC_NEXT_REPOS").is_some_and(|path| path.is_empty());
    if st.eval || state_off || std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        return None;
    }
    let core = adlc_packs::binary_version();
    let now = jiff::Timestamp::now().as_second();
    let file = crate::dashboard::repos::state_folder()?.join("update-check.json");
    let dates = match read_check(&file, core, now) {
        Some(dates) => dates,
        None => {
            let dates = fetch_dates(&repo.top);
            write_check(&file, core, now, &dates);
            dates
        }
    };
    old_core_notice(
        dates.core_time,
        dates
            .newest
            .as_ref()
            .map(|(target, time)| (target.as_str(), *time)),
    )
}

/// The dates that the check compares.
struct Dates {
    core_time: Option<i64>,
    newest: Option<(String, i64)>,
}

fn read_check(file: &Path, core: &str, now: i64) -> Option<Dates> {
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let checked = value["checkedAt"].as_i64()?;
    if value["core"].as_str()? != core || !(0..CHECK_EVERY).contains(&(now - checked)) {
        return None;
    }
    let newest = match (value["target"].as_str(), value["newest"].as_i64()) {
        (Some(target), Some(time)) => Some((target.to_owned(), time)),
        _ => None,
    };
    Some(Dates {
        core_time: value["coreTime"].as_i64(),
        newest,
    })
}

fn write_check(file: &Path, core: &str, now: i64, dates: &Dates) {
    let value = serde_json::json!({
        "core": core,
        "checkedAt": now,
        "coreTime": dates.core_time,
        "target": dates.newest.as_ref().map(|(target, _)| target),
        "newest": dates.newest.as_ref().map(|(_, time)| time),
    });
    if let Some(folder) = file.parent()
        && std::fs::create_dir_all(folder).is_ok()
    {
        let _ = adlc_evidence::write_atomic(file, value.to_string().as_bytes());
    }
}

/// Ask GitHub for the newest build of the core's own source, and for the core's own date when the
/// build does not hold it. A branch core compares with main. A release core, which has no build
/// commit, compares with the newest release.
fn fetch_dates(top: &Path) -> Dates {
    let none = Dates {
        core_time: None,
        newest: None,
    };
    let Ok(explicit) = crate::github_token::explicit_gh() else {
        return none;
    };
    let deadline = std::time::Instant::now() + CHECK_LIMIT;
    let get =
        |path: &str| crate::named_issue::gh_api(top, explicit.as_deref(), path, deadline).ok();
    let repository = crate::build_info::REPOSITORY;
    match crate::build_info::Build::current() {
        Some(build) => {
            let Some(core_time) = build.time else {
                return none;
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
            Dates {
                core_time: Some(core_time),
                newest,
            }
        }
        None => {
            let releases = get(&format!("repos/{repository}/releases?per_page=20"))
                .and_then(|bytes| crate::update::releases_from_json(&bytes))
                .unwrap_or_default();
            let tag = format!("v{VERSION}");
            Dates {
                core_time: releases
                    .iter()
                    .find(|release| release.tag == tag)
                    .and_then(|release| release.published),
                newest: releases
                    .first()
                    .and_then(|release| Some((release.tag.clone(), release.published?))),
            }
        }
    }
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
        std::fs::create_dir_all(dir.join("crates/adlc-core")).unwrap();
        std::fs::write(
            dir.join("crates/adlc-core/Cargo.toml"),
            "[package]\nname = \"adlc-core\"\nversion.workspace = true\n",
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

    // `old_core_notice(core_time, newest)`: the core's build time, and the update target of its
    // own source with that target's time, both in Unix seconds. The target is `main` for a
    // branch core and the newest release's tag for a release core. Dates show in UTC.
    type Words = Option<&'static [&'static str]>;
    type Newest = Option<(&'static str, i64)>;
    const DEC_18: i64 = 1_797_595_200;
    const DEC_21: i64 = 1_797_854_400;

    #[test]
    fn old_core_notice_names_dates_and_route() {
        // (core time, newest target and time, words of the notice or no notice)
        let cases: [(i64, (&str, i64), Words); 6] = [
            (
                DEC_18,
                ("main", DEC_21),
                Some(&[
                    "This core is from Dec 18",
                    "main is from Dec 21",
                    "adlc-next update main --yes",
                ]),
            ),
            (
                DEC_18,
                ("v0.2.0", DEC_21),
                Some(&[
                    "This core is from Dec 18",
                    "v0.2.0 is from Dec 21",
                    "adlc-next update v0.2.0 --yes",
                ]),
            ),
            // Any newer build counts, however small the margin.
            (
                DEC_21,
                ("main", DEC_21 + 1),
                Some(&["This core is from Dec 21", "main is from Dec 21"]),
            ),
            (DEC_21, ("main", DEC_21), None),
            (DEC_21, ("v0.2.0", DEC_21), None),
            // A core from after the newest build of its source is not old.
            (DEC_21, ("main", DEC_18), None),
        ];
        for (core, (target, newest), words) in cases {
            let got = old_core_notice(Some(core), Some((target, newest)));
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
    fn old_core_notice_is_silent_without_dates() {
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
            assert_eq!(old_core_notice(core, newest), None, "{core:?} {newest:?}");
        }
    }
}
