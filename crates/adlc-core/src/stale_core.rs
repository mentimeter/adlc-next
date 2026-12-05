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
    let head = crate::git::git(top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .ok()
        .map(|out| out.trim().to_ascii_lowercase())
        .filter(|head| !head.is_empty());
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

/// The owner's routes to a newer core. Claude Code's tool has no `confirm` action, so under
/// Claude Code the core's page is not a route.
pub(crate) fn update_routes(claude_code: bool) -> &'static str {
    if claude_code {
        "Update the core. In a local session, the owner runs adlc-next update in their own terminal. For a release build in a run, the owner runs the adlc-next update --remote command from the updateElsewhere field of adlc-next status on their own machine. Otherwise, start a new session in an environment that builds from main. A cloud environment can reuse a container, so change its setup script to force a fresh build."
    } else {
        "Update the core. The owner runs adlc-next update in their terminal, or confirms kind update-core on the core's page. For a release build in a run, the updateElsewhere field of adlc-next status gives the owner's adlc-next update --remote command."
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
pub(crate) fn base_route(claude_code: bool) -> String {
    format!(
        "For a core built from the run's base, update the core from main just before start, which bases the run on the newest main. {}",
        update_routes(claude_code)
    )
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

    fn config(message: &str) -> Refusal {
        Refusal::new("config", message, "Fix humanGates, then retry.")
    }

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

    #[test]
    fn an_unknown_key_says_the_core_is_older_and_names_the_routes() {
        let original = ".adlc/config.json or the policy file: unknown key humanGates.promptApproval. Remove it; use only level.";
        let unknown = explain_with(config(original), Order::Unknown, "0.1.0", None, true);
        assert_eq!(unknown.code, "config");
        assert_eq!(
            unknown.message,
            format!(
                "{original} This core may be older than the repository: adlc-next 0.1.0 (no build commit) does not know humanGates.promptApproval, and a newer adlc-next may. If so, do not remove the key."
            ),
            "{unknown:?}"
        );
        assert!(
            unknown
                .next
                .starts_with("Fix humanGates, then retry. Update the core.")
                && unknown.next.contains("adlc-next update --remote")
                && unknown
                    .next
                    .contains("start a new session in an environment that builds from main")
                && !unknown.next.contains("confirm"),
            "{unknown:?}"
        );

        let older = explain_with(
            config(original),
            Order::Older(
                "its build commit 01234567 is behind HEAD 89abcdef of this checkout".into(),
            ),
            "0.1.0",
            Some("0123456789012345678901234567890123456789"),
            false,
        );
        assert!(
            older
                .message
                .contains("(build commit 01234567), its build commit 01234567 is behind")
                && older.next.starts_with("Do not remove the key. ")
                && older.next.contains("kind update-core"),
            "{older:?}"
        );

        // A core that is not older keeps the typo fix.
        let typo = explain_with(config(original), Order::NotOlder, "0.1.0", None, true);
        assert_eq!(typo.message, original);
        // Other refusals pass through.
        let other = Refusal::new(
            "config",
            "pullRequest.feedbackRounds is not valid.",
            "Fix it.",
        );
        assert_eq!(
            explain_with(other.clone(), Order::Unknown, "0.1.0", None, true).message,
            other.message
        );
        let state = Refusal::new("state", original, "Fix it.");
        assert_eq!(
            explain_with(state, Order::Unknown, "0.1.0", None, true).message,
            original
        );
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
        // The notice names the supported way to a core built for the base.
        assert!(behind.contains(
            "For a core built from the run's base, update the core from main just before start, which bases the run on the newest main."
        ));
        assert!(behind.contains("confirms kind update-core"), "{behind}");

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
}
