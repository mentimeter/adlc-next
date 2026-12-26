use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub enum Verdict {
    Pass,
    Eval,
    Warn,
    Fail,
    Off,
    Refused,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub verdict: Verdict,
    pub text: String,
    pub retroactive: Option<Retroactive>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Retroactive {
    pub base: String,
    pub head: String,
    pub commit_count: usize,
    pub commits: Vec<ExistingCommit>,
    pub owner: String,
    pub intent: String,
}

#[derive(Serialize)]
pub struct ExistingCommit {
    pub sha: String,
    pub subject: String,
}

impl Retroactive {
    pub(crate) fn text(
        &self,
        config_only_no_test: bool,
        preserved_behaviour_no_test: bool,
    ) -> String {
        let mut text = format!(
            "Retroactive run: {} commits on base {}, up to {}.\n",
            self.commit_count,
            &self.base[..12],
            &self.head[..12]
        );
        for commit in &self.commits {
            text.push_str(&format!("- {} {}\n", &commit.sha[..7], commit.subject));
        }
        if self.commit_count > self.commits.len() {
            text.push_str(&format!(
                "+{} more\n",
                self.commit_count - self.commits.len()
            ));
        }
        text.push_str(&format!("{}\nIntent: from {}.\n", self.owner, self.intent));
        if config_only_no_test {
            text.push_str("No new test was required for this approved config-only change; no base-test proof was made.\n");
        } else if preserved_behaviour_no_test {
            text.push_str("No new test was required for this approved behaviour-preserving change; base-proof ran the base tests.\n");
        } else {
            text.push_str(
                "Tests were not written first. ADLC proved them against the base (base-proof).\n",
            );
        }
        text
    }
}

/// Names are untrusted data, not Markdown or GitHub mentions.
pub(crate) fn name(value: &str) -> String {
    quoted(value, 80)
}

/// Untrusted text as one code span of at most `limit` characters.
pub(crate) fn quoted(value: &str, limit: usize) -> String {
    let mut chars = value
        .chars()
        .filter(|c| !c.is_control() && !['\u{2028}', '\u{2029}'].contains(c));
    let text: String = chars
        .by_ref()
        .take(limit)
        .map(|c| match c {
            '`' => '\'',
            '@' => '＠',
            _ => c,
        })
        .collect();
    let suffix = if chars.next().is_some() { "…" } else { "" };
    format!("`{text}{suffix}`")
}
impl Report {
    pub fn exit_code(&self) -> i32 {
        if matches!(self.verdict, Verdict::Fail | Verdict::Refused) {
            1
        } else {
            0
        }
    }
}
