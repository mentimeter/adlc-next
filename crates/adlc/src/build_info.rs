//! What `adlc-next --version` prints. `adlc-next update <branch>` passes the branch, the commit and its time to
//! the build. A build that knows only its commit prints the commit alone. A build without a commit prints only the
//! version.

use jiff::{Timestamp, tz::TimeZone};

/// The repository that releases and branch builds come from.
pub(crate) const REPOSITORY: &str = "mentimeter/adlc-next";

/// Where a build came from. Only the commit is required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Build {
    pub branch: Option<String>,
    pub commit: String,
    /// The commit time, in seconds since the Unix epoch.
    pub time: Option<i64>,
}

impl Build {
    /// The build values, or `None` for a build without a valid commit. An unexpected branch or time counts as
    /// unknown, so it never reaches the terminal.
    pub(crate) fn from_parts(
        branch: Option<&str>,
        commit: Option<&str>,
        time: Option<&str>,
    ) -> Option<Self> {
        let commit = commit?;
        (commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Self {
            branch: branch
                .filter(|branch| valid_branch(branch))
                .map(str::to_owned),
            commit: commit.to_ascii_lowercase(),
            time: time.and_then(|time| time.parse::<i64>().ok()),
        })
    }

    pub(crate) fn current() -> Option<Self> {
        Self::from_parts(
            option_env!("ADLC_BUILD_BRANCH"),
            option_env!("ADLC_BUILD_COMMIT"),
            option_env!("ADLC_BUILD_COMMIT_TIME"),
        )
    }
}

/// The commit time that the build bakes in, in Unix seconds. A branch build bakes the commit
/// and its time. A release build bakes only the commit time of its tag, so its version line
/// stays `adlc-next <version>`.
pub(crate) fn commit_time() -> Option<i64> {
    option_env!("ADLC_BUILD_COMMIT_TIME").and_then(|time| time.trim().parse().ok())
}

/// Whether this core is an official release build: it has no build commit, and the release
/// workflow baked the commit of its tag. A branch build and a local build are not.
pub(crate) fn release_build() -> bool {
    Build::current().is_none()
        && option_env!("ADLC_RELEASE_COMMIT").is_some_and(|commit| {
            let commit = commit.trim();
            commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// A branch name that `update` accepts and that is safe to print: no leading `-`, no `..`, and only
/// letters, digits and `._/-`.
pub(crate) fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '/', '.'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("..")
        && !branch.contains("//")
        && !branch.ends_with(".lock")
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

pub(crate) fn commit_url(commit: &str) -> String {
    format!("https://github.com/{REPOSITORY}/commit/{commit}")
}

/// The system time zone, or UTC when it cannot be read.
pub(crate) fn local_zone() -> TimeZone {
    TimeZone::try_system().unwrap_or(TimeZone::UTC)
}

/// `2026-11-22 20:33 CET`: the time in `zone`, labelled with the zone's name when it has letters, else with
/// its offset from GMT, such as `GMT+1` or `GMT-3:30`.
pub(crate) fn local_time(seconds: i64, zone: &TimeZone) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return "unknown time".into();
    };
    let info = zone.to_offset_info(timestamp);
    let civil = info.offset().to_datetime(timestamp);
    let abbreviation = info.abbreviation();
    let label = if !abbreviation.is_empty() && abbreviation.bytes().all(|b| b.is_ascii_alphabetic())
    {
        abbreviation.to_owned()
    } else {
        gmt_offset(info.offset().seconds())
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} {label}",
        civil.year(),
        civil.month(),
        civil.day(),
        civil.hour(),
        civil.minute()
    )
}

fn gmt_offset(seconds: i32) -> String {
    if seconds == 0 {
        return "GMT".into();
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.unsigned_abs() / 60;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    if minutes == 0 {
        format!("GMT{sign}{hours}")
    } else {
        format!("GMT{sign}{hours}:{minutes:02}")
    }
}

/// The `--version` line. On a terminal that shows links, the short commit id links to the commit; elsewhere
/// the full commit URL follows on the same line.
pub(crate) fn version_line(
    version: &str,
    build: Option<&Build>,
    zone: &TimeZone,
    links: bool,
) -> String {
    let Some(build) = build else {
        return format!("adlc-next {version}");
    };
    let short = &build.commit[..8];
    let url = commit_url(&build.commit);
    let branch = build
        .branch
        .as_deref()
        .map(|branch| format!("{branch} "))
        .unwrap_or_default();
    let time = build
        .time
        .map(|time| format!(", {}", local_time(time, zone)))
        .unwrap_or_default();
    if links {
        format!("adlc-next {version} ({branch}\x1b]8;;{url}\x1b\\{short}\x1b]8;;\x1b\\{time})")
    } else {
        format!("adlc-next {version} ({branch}{short}{time}) {url}")
    }
}

/// The line this binary prints for `--version`.
pub fn current_version_line(terminal: bool) -> String {
    let links = terminal && std::env::var("TERM").map_or(true, |term| term != "dumb");
    version_line(
        crate::version(),
        Build::current().as_ref(),
        &local_zone(),
        links,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "b8b4016f0123456789abcdef0123456789abcdef";

    fn build(time: i64) -> Build {
        Build::from_parts(Some("main"), Some(COMMIT), Some(&time.to_string())).unwrap()
    }

    fn stockholm() -> TimeZone {
        TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap()
    }

    #[test]
    fn a_build_without_a_commit_prints_only_the_version() {
        assert_eq!(
            version_line("1.2.3", None, &stockholm(), true),
            "adlc-next 1.2.3"
        );
        assert_eq!(Build::from_parts(Some("main"), None, Some("1")), None);
        assert_eq!(Build::from_parts(None, None, None), None);
    }

    #[test]
    fn an_unexpected_commit_counts_as_no_commit() {
        for commit in [
            "b8b4016f",
            "zz8b4016f0123456789abcdef0123456789abcde",
            "b8b4016f0123456789abcdef0123456789abcdef0",
            "b8b4016f0123456789abcdef012345678\x1b[2J",
        ] {
            assert_eq!(
                Build::from_parts(Some("main"), Some(commit), Some("1")),
                None,
                "{commit}"
            );
        }
    }

    #[test]
    fn an_unexpected_branch_or_time_counts_as_unknown() {
        for branch in ["-main", "main\x1b[2J", "a..b"] {
            let build = Build::from_parts(Some(branch), Some(COMMIT), Some("1")).unwrap();
            assert_eq!(build.branch, None, "{branch:?}");
            assert_eq!(build.time, Some(1));
        }
        let build = Build::from_parts(Some("main"), Some(COMMIT), Some("noon")).unwrap();
        assert_eq!((build.branch.as_deref(), build.time), (Some("main"), None));
    }

    #[test]
    fn a_build_with_only_a_commit_prints_the_commit_contract() {
        let build = Build::from_parts(None, Some(COMMIT), None).unwrap();
        let url = format!("https://github.com/mentimeter/adlc-next/commit/{COMMIT}");
        assert_eq!(
            version_line("1.2.3", Some(&build), &stockholm(), false),
            format!("adlc-next 1.2.3 (b8b4016f) {url}")
        );
        assert_eq!(
            version_line("1.2.3", Some(&build), &stockholm(), true),
            format!("adlc-next 1.2.3 (\x1b]8;;{url}\x1b\\b8b4016f\x1b]8;;\x1b\\)")
        );
        let branch = Build::from_parts(Some("main"), Some(COMMIT), None).unwrap();
        assert_eq!(
            version_line("1.2.3", Some(&branch), &stockholm(), false),
            format!("adlc-next 1.2.3 (main b8b4016f) {url}")
        );
        let time = Build::from_parts(None, Some(COMMIT), Some("1795375982")).unwrap();
        assert_eq!(
            version_line("1.2.3", Some(&time), &stockholm(), false),
            format!("adlc-next 1.2.3 (b8b4016f, 2026-11-22 20:33 CET) {url}")
        );
    }

    #[test]
    fn a_piped_branch_build_shows_branch_commit_time_and_url() {
        // 2026-11-22 19:33:02 UTC is 20:33 in Stockholm winter time.
        assert_eq!(
            version_line(
                "0.1.0-alpha.6",
                Some(&build(1_795_375_982)),
                &stockholm(),
                false
            ),
            format!(
                "adlc-next 0.1.0-alpha.6 (main b8b4016f, 2026-11-22 20:33 CET) https://github.com/mentimeter/adlc-next/commit/{COMMIT}"
            )
        );
    }

    #[test]
    fn a_terminal_branch_build_links_the_short_commit() {
        let line = version_line(
            "0.1.0-alpha.6",
            Some(&build(1_795_375_982)),
            &stockholm(),
            true,
        );
        assert_eq!(
            line,
            format!(
                "adlc-next 0.1.0-alpha.6 (main \x1b]8;;https://github.com/mentimeter/adlc-next/commit/{COMMIT}\x1b\\b8b4016f\x1b]8;;\x1b\\, 2026-11-22 20:33 CET)"
            )
        );
    }

    #[test]
    fn local_time_follows_summer_time_switches() {
        let zone = stockholm();
        // 2026-03-29 00:59:59 UTC and 01:00:00 UTC: the spring switch.
        assert_eq!(local_time(1_774_745_999, &zone), "2026-03-29 01:59 CET");
        assert_eq!(local_time(1_774_746_000, &zone), "2026-03-29 03:00 CEST");
        // 2026-10-25 00:59:59 UTC and 01:00:00 UTC: the autumn switch.
        assert_eq!(local_time(1_792_889_999, &zone), "2026-10-25 02:59 CEST");
        assert_eq!(local_time(1_792_890_000, &zone), "2026-10-25 02:00 CET");
    }

    #[test]
    fn a_zone_without_letters_shows_its_offset() {
        let plus_one = TimeZone::posix("<+01>-1").unwrap();
        assert_eq!(
            local_time(1_795_375_982, &plus_one),
            "2026-11-22 20:33 GMT+1"
        );
        let minus = TimeZone::posix("<-0330>3:30").unwrap();
        assert_eq!(
            local_time(1_795_375_982, &minus),
            "2026-11-22 16:03 GMT-3:30"
        );
        let zero = TimeZone::posix("<+00>0").unwrap();
        assert_eq!(local_time(1_795_375_982, &zero), "2026-11-22 19:33 GMT");
    }

    #[test]
    fn utc_is_labelled_utc() {
        assert_eq!(
            local_time(1_795_375_982, &TimeZone::UTC),
            "2026-11-22 19:33 UTC"
        );
    }

    #[test]
    fn branch_names_reject_options_and_control_text() {
        for good in ["main", "feat/652-update-verb", "fix_1.2", "v-next"] {
            assert!(valid_branch(good), "{good}");
        }
        for bad in [
            "", "-x", "--help", "a b", "a..b", "a//b", "/a", "a/", "x.lock", "a\nb", "a;b", "a$b",
            ".x",
        ] {
            assert!(!valid_branch(bad), "{bad:?}");
        }
    }
}
