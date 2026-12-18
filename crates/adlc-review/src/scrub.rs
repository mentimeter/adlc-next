//! Review packets use the evidence scrubber (`adlc_evidence::scrub_with_kinds`), so
//! review and evidence redact the same forms. Review markers name the kind, as in
//! `<redacted:token>`. This module only binds the scrubber to the environment.

/// Names the scrub rules in each packet manifest. Change it when the rules change.
pub const SCRUB_VERSION: &str = "adlc.scrub/4";

/// Redacts known credential values and common secret forms (contract §9.4).
pub fn scrub(text: &str) -> String {
    let known = adlc_evidence::labelled_known_from_env();
    let known: Vec<_> = known
        .iter()
        .map(|(label, value)| (*label, value.as_str()))
        .collect();
    adlc_evidence::scrub_with_kinds(text, &known)
}

/// Do not archive an answer or error that echoes a diff, even as escaped JSON.
pub fn evidence_text(text: &str) -> String {
    let scrubbed = scrub(text);
    if scrubbed.contains("diff --git ") || scrubbed.lines().any(|line| line.starts_with("@@ ")) {
        "<redacted:diff-copy>".into()
    } else {
        scrubbed
    }
}
