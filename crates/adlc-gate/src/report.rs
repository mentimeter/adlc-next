#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Warn,
    Fail,
    Off,
    Refused,
}
pub struct Report {
    pub verdict: Verdict,
    pub text: String,
}

/// Names are untrusted data, not Markdown or GitHub mentions.
pub(crate) fn name(value: &str) -> String {
    let mut chars = value
        .chars()
        .filter(|c| !c.is_control() && !['\u{2028}', '\u{2029}'].contains(c));
    let text: String = chars
        .by_ref()
        .take(80)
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
