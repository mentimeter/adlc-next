//! The small line that ends the ADLC block and the run report: the adlc-next build and the date of
//! the run or of the build, such as `ADLC 03ca49e (Dec 20, 2026)` for a branch build or
//! `ADLC 0.1.0-alpha.6 (Dec 20, 2026)` for a release (contract §6, "`pull-request`: the ADLC
//! block").
//!
//! It comes from the `stats` section of the run record only, so the same record always gives
//! the same line: the last core build that the section names, and the day of that build. A build
//! with no known day shows the end of the run's last step.
use serde_json::Value;

/// The parts of the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VersionLine {
    /// The adlc-next version, such as `0.1.0-alpha.6`.
    pub(crate) version: String,
    /// The full build commit, when the build names one.
    pub(crate) commit: Option<String>,
    /// The day that ADLC was built, when the record knows it, else the day that the run's last
    /// step ended, in UTC, such as `Dec 20, 2026`.
    pub(crate) date: Option<String>,
}

impl VersionLine {
    /// The line of the record's `stats` section, or `None` when it names no core build.
    pub(crate) fn read(stats: &Value) -> Option<Self> {
        let core = crate::run_stats::read::adlc_builds(stats)?
            .as_array()?
            .iter()
            .rev()
            .find(|core| core["build"].is_string())?;
        let build = core["build"].as_str()?;
        let (version, rest) = build.split_once('+').unwrap_or((build, ""));
        let commit = rest
            .strip_prefix("commit.")
            .filter(|sha| sha.len() >= 7 && sha.chars().all(|ch| ch.is_ascii_hexdigit()))
            .map(str::to_owned);
        let version = version.trim();
        if version.is_empty()
            || version
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return None;
        }
        Some(Self {
            version: version.to_owned(),
            commit,
            date: build_day(core).or_else(|| last_end(stats).and_then(short_date)),
        })
    }

    fn commit_url(commit: &str) -> String {
        format!(
            "https://github.com/{}/commit/{commit}",
            crate::build_info::REPOSITORY
        )
    }

    /// `ADLC <build>`, then the date in brackets. The build is the commit of a branch build,
    /// linked, or the version of a release, which names no commit. `text` escapes the version,
    /// `link` makes the commit link.
    fn parts(&self, text: impl Fn(&str) -> String, link: impl Fn(&str, &str) -> String) -> String {
        let build = match &self.commit {
            Some(commit) => link(&commit[..7], &Self::commit_url(commit)),
            None => text(&self.version),
        };
        match &self.date {
            Some(date) => format!("ADLC {build} ({date})"),
            None => format!("ADLC {build}"),
        }
    }

    /// The line for the description: `<sub>ADLC [03ca49e](url) (Dec 20, 2026)</sub>`.
    pub(crate) fn markdown(&self) -> String {
        let line = self.parts(super::follow_ups::plain, |label, url| {
            format!("[{label}]({url})")
        });
        format!("<sub>{line}</sub>")
    }

    /// The line for the run report page.
    pub(crate) fn html(&self) -> String {
        let escape = super::run_report::escape;
        let line = self.parts(escape, |label, url| {
            format!("<a href=\"{}\">{}</a>", escape(url), escape(label))
        });
        format!("<p class=\"muted\"><small>{line}</small></p>")
    }
}

/// The day that ADLC was built, from its `commitTime` in Unix seconds, when it has one.
fn build_day(core: &Value) -> Option<String> {
    let seconds = u64::try_from(core["commitTime"].as_i64()?).ok()?;
    short_date(seconds.checked_mul(1000)?)
}

/// The latest time, in Unix milliseconds, that a step of the section ended: the start of a
/// round plus its wall time, over the steps and the feedback rounds.
fn last_end(stats: &Value) -> Option<u64> {
    let rounds = stats["feedbackRounds"].as_array().into_iter().flatten();
    stats["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(rounds.flat_map(|round| round["steps"].as_array().into_iter().flatten()))
        .flat_map(|step| step["rounds"].as_array().into_iter().flatten())
        .filter_map(|round| {
            Some(
                round["startedAt"]
                    .as_u64()?
                    .saturating_add(round["wallMs"].as_u64()?),
            )
        })
        .max()
}

/// `ms` as a short date in UTC, such as `Dec 20, 2026`.
fn short_date(ms: u64) -> Option<String> {
    let time = jiff::Timestamp::from_millisecond(i64::try_from(ms).ok()?).ok()?;
    Some(
        time.to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .strftime("%b %-d, %Y")
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_line_names_the_last_build_and_its_day_or_the_day_of_the_last_step() {
        let sha = "03ca49e0cd6d312facc0f5382b0fcebc6bea6445";
        let url = format!("https://github.com/mentimeter/adlc-next/commit/{sha}");
        // (stats, markdown or None)
        let cases = [
            (
                json!({"adlcBuilds": [{"build": "0.1.0+commit.f9c03a9"}, {"build": format!("0.1.0-alpha.6+commit.{sha}")}],
                    "steps": [{"rounds": [{"startedAt": 1_797_000_000_000_u64, "wallMs": 1000}]}],
                    "feedbackRounds": [{"steps": [{"rounds": [{"startedAt": 1_797_800_000_000_u64, "wallMs": 5}]}]}]}),
                Some(format!("<sub>ADLC [03ca49e]({url}) (Dec 20, 2026)</sub>")),
            ),
            // A release names no commit: its version stands in.
            (
                json!({"adlcBuilds": [{"build": "0.1.0-alpha.6+binary.3f2a"}],
                    "steps": [{"rounds": [{"startedAt": 1_797_800_000_000_u64, "wallMs": 5}]}]}),
                Some("<sub>ADLC 0.1.0-alpha.6 (Dec 20, 2026)</sub>".to_owned()),
            ),
            (
                json!({"adlcBuilds": [{"build": "0.1.0+3f2a"}], "steps": []}),
                Some("<sub>ADLC 0.1.0</sub>".to_owned()),
            ),
            (json!({"adlcBuilds": [{"build": "bad version"}]}), None),
            (json!({"steps": []}), None),
            // The build's own day stands in for the day of the run, in UTC.
            (
                json!({"adlcBuilds": [{"build": format!("0.1.0-alpha.6+commit.{sha}"), "commitTime": 1_797_551_999_u64}],
                    "steps": [{"rounds": [{"startedAt": 1_797_800_000_000_u64, "wallMs": 5}]}]}),
                Some(format!("<sub>ADLC [03ca49e]({url}) (Dec 17, 2026)</sub>")),
            ),
            (
                json!({"adlcBuilds": [{"build": format!("0.1.0-alpha.6+commit.{sha}"), "commitTime": 1_797_552_000_u64}],
                    "steps": [{"rounds": [{"startedAt": 1_797_800_000_000_u64, "wallMs": 5}]}]}),
                Some(format!("<sub>ADLC [03ca49e]({url}) (Dec 18, 2026)</sub>")),
            ),
            // The last core's time counts, and the build day shows without any step.
            (
                json!({"adlcBuilds": [{"build": "0.1.0+commit.f9c03a9", "commitTime": 1_797_000_000_u64}, {"build": "0.1.0-alpha.6+binary.3f2a", "commitTime": 1_797_540_000_u64}],
                    "steps": []}),
                Some("<sub>ADLC 0.1.0-alpha.6 (Dec 17, 2026)</sub>".to_owned()),
            ),
            // A last core without a time keeps the day of the run.
            (
                json!({"adlcBuilds": [{"build": "0.1.0+commit.f9c03a9", "commitTime": 1_797_000_000_u64}, {"build": "0.1.0-alpha.6+binary.3f2a"}],
                    "steps": [{"rounds": [{"startedAt": 1_797_800_000_000_u64, "wallMs": 5}]}]}),
                Some("<sub>ADLC 0.1.0-alpha.6 (Dec 20, 2026)</sub>".to_owned()),
            ),
            // A time that is not a count of seconds is not a build day.
            (
                json!({"adlcBuilds": [{"build": "0.1.0-alpha.6+binary.3f2a", "commitTime": "soon"}],
                    "steps": [{"rounds": [{"startedAt": 1_797_800_000_000_u64, "wallMs": 5}]}]}),
                Some("<sub>ADLC 0.1.0-alpha.6 (Dec 20, 2026)</sub>".to_owned()),
            ),
        ];
        for (stats, want) in cases {
            let got = VersionLine::read(&stats).map(|line| line.markdown());
            assert_eq!(got, want, "{stats}");
        }
    }
}
