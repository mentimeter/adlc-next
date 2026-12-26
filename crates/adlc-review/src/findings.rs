use crate::{Result, packet::Packet, scrub::scrub};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}
impl Severity {
    /// Whether the severity names a defect: `medium` or higher. A `low` finding is a
    /// suggestion: the change is correct without its fix (contract §6, "Review: finding
    /// severity").
    pub fn is_defect(self) -> bool {
        self >= Severity::Medium
    }
}
pub const DELETION_RULE: &str = "For a deletion-only +N,0 hunk cite max(N,1) as its anchor line; for a deleted file, or a file whose diff shows no hunk, cite line 1.";
pub const EARLIER_RULE: &str = "In a later round, `earlier` lists the paths this run changed before the new change. It holds the earlier diff of the files in `files` that the run had already changed; its line numbers are from before the new change. An earlier round reviewed them. Raise findings only on `files`, and do not report as missing a test or code that `earlier` holds.";
pub use crate::finding_rules::{FIX_RULE, LINT_ADVICE_RULE, SEVERITY_RULE};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportedFinding {
    severity: Severity,
    path: String,
    line: u32,
    text: String,
    #[serde(default)]
    problem: Option<String>,
    #[serde(default)]
    impact: Option<String>,
    #[serde(default)]
    fix: Option<String>,
    #[serde(default)]
    risk: Option<String>,
    #[serde(default)]
    tag: Option<adlc_evidence::review_tags::ReviewTag>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    findings: Vec<ReportedFinding>,
    #[serde(default, rename = "removalConfirmations")]
    removal_confirmations: Option<Vec<adlc_packs::test_removal::Confirmation>>,
    #[serde(default, rename = "passOnBaseClasses")]
    pass_on_base_classes: Option<Vec<crate::pass_on_base::ClassEntry>>,
    #[serde(default, rename = "preservedBehaviours")]
    preserved_behaviours: Option<Vec<adlc_evidence::PreservedBehaviour>>,
    #[serde(default, rename = "testWeakened")]
    test_weakened: Option<bool>,
}
/// A harness reviewer's answer. A subagent that the harness stops at its step limit can end
/// with a valid findings list, so the answer must also state that the review finished.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HarnessReply {
    #[allow(dead_code)]
    findings: Vec<ReportedFinding>,
    #[serde(default)]
    complete: Option<bool>,
    #[serde(default, rename = "removalConfirmations")]
    #[allow(dead_code)]
    removal_confirmations: Option<Vec<adlc_packs::test_removal::Confirmation>>,
    #[serde(default, rename = "passOnBaseClasses")]
    #[allow(dead_code)]
    pass_on_base_classes: Option<Vec<crate::pass_on_base::ClassEntry>>,
    #[serde(default, rename = "preservedBehaviours")]
    #[allow(dead_code)]
    preserved_behaviours: Option<Vec<adlc_evidence::PreservedBehaviour>>,
    #[serde(default, rename = "testWeakened")]
    #[allow(dead_code)]
    test_weakened: Option<bool>,
}
/// The text a harness reviewer's answer must carry to state that its review finished.
pub const COMPLETE_RULE: &str = "Set `complete` to true only after you have reviewed the whole packet. An answer without `\"complete\": true` is refused, also with no findings.";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub id: String,
    pub reviewer: String,
    pub severity: Severity,
    pub path: String,
    pub line: u32,
    pub text: String,
    /// What goes wrong, in one plain sentence for a reader who does not write code. People see
    /// it on the finding's card; agents read `text`. See [`short_text`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Why it matters, or why the risk is small, in one plain sentence for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact: Option<String>,
    /// The suggested fix, in one plain sentence for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// The short kind of risk that the finding names, such as `overflow`. With the path and
    /// the line, it is the finding's risk key: the final summary lists findings with the same
    /// key as one item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<String>,
    /// A reviewer-proposed reason for raising the change's level. The `tests` reviewer gives
    /// none. The verifier confirms the finding and, in a separate tag verdict, its tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<adlc_evidence::review_tags::ReviewTag>,
    /// The other reviewers' findings that make the same claim. Their ids and
    /// reviewers stay here, so each source stays traceable after the merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merged: Vec<Source>,
}
/// One reviewer finding that was merged into another finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub reviewer: String,
}
/// The most characters of one short field (`problem`, `impact` or `fix`) of a finding.
pub const MAX_SHORT_CHARS: usize = 140;
/// What the schema says about `problem`.
pub const PROBLEM_RULE: &str = "One plain sentence for a person who does not write code: what goes wrong. At most 120 characters. Use no code names, file paths or section numbers.";
/// What the schema says about `impact`.
pub const IMPACT_RULE: &str = "One plain sentence for a person who does not write code: why it matters, or why the risk is small. At most 120 characters. Use no code names, file paths or section numbers.";
/// What the schema says about `fix`.
pub const SHORT_FIX_RULE: &str = "One plain sentence for a person who does not write code: the suggested fix. At most 120 characters. Use no code names, file paths or section numbers. If you did not check that a fix works, say what to check.";

/// A short field of a finding as ADLC keeps it: scrubbed, on one line, and at most
/// [`MAX_SHORT_CHARS`] characters. A longer text is kept as far as its last whole sentence that
/// fits, else cut at a word with `…`. `None` when nothing is left. The full text stays in `text`.
pub fn short_text(text: &str) -> Option<String> {
    let scrubbed = crate::scrub::evidence_text(&scrub(text));
    let line = scrubbed
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= MAX_SHORT_CHARS {
        return Some(line);
    }
    let window: String = line.chars().take(MAX_SHORT_CHARS).collect();
    let sentence_end = window
        .char_indices()
        .filter(|(_, ch)| matches!(ch, '.' | '!' | '?'))
        .map(|(at, ch)| at + ch.len_utf8())
        .rfind(|end| window[*end..].is_empty() || window[*end..].starts_with(' '));
    if let Some(end) = sentence_end
        && window[..end].chars().count() >= MAX_SHORT_CHARS / 3
    {
        return Some(window[..end].to_owned());
    }
    let kept: String = line.chars().take(MAX_SHORT_CHARS - 1).collect();
    let cut = kept
        .rsplit_once(' ')
        .map_or(kept.as_str(), |(head, _)| head);
    Some(format!(
        "{}…",
        cut.trim_end_matches([',', ';', ':', ' ']).trim_end()
    ))
}

/// The most characters of a finding's risk kind.
pub const MAX_RISK_CHARS: usize = 40;
/// What the reviewer schema says about `risk`.
pub const RISK_RULE: &str = "A short kind of risk in lowercase words joined by hyphens, such as `overflow` or `missing-test`, or null. Findings on the same path and line with the same risk are one risk.";
/// A reported risk kind as the risk key holds it: lowercase ASCII letters, digits and single
/// hyphens, at most [`MAX_RISK_CHARS`] characters. `None` when nothing is left.
pub fn risk_kind(text: &str) -> Option<String> {
    let mut kind = String::new();
    for ch in text.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            kind.push(ch);
        } else if !kind.is_empty() && !kind.ends_with('-') {
            kind.push('-');
        }
        if kind.chars().count() >= MAX_RISK_CHARS {
            break;
        }
    }
    let kind = kind.trim_end_matches('-');
    (!kind.is_empty()).then(|| kind.to_owned())
}
/// The reviewer whose findings carry no tag: a tag describes the risk of the product change,
/// never how well a change is tested (contract §6, "Review: findings that raise the level").
pub const UNTAGGED_REVIEWER: &str = "tests";
impl Finding {
    /// The finding's risk key: its path, its line and its risk kind. `None` without a kind.
    pub fn risk_key(&self) -> Option<(&str, u32, &str)> {
        self.risk
            .as_deref()
            .map(|risk| (self.path.as_str(), self.line, risk))
    }
    /// Each reviewer that raised this claim: its own reviewer first, then the merged sources.
    pub fn reviewers(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.reviewer.as_str())
            .chain(self.merged.iter().map(|s| s.reviewer.as_str()))
    }
    /// The tag, when a reviewer that may tag raised the finding.
    pub fn eligible_tag(&self) -> Option<adlc_evidence::review_tags::ReviewTag> {
        self.tag.filter(|_| {
            self.reviewers()
                .any(|reviewer| reviewer != UNTAGGED_REVIEWER)
        })
    }
}
/// Finding text compared without letter case and with each run of white space as one space.
fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
/// Whether two findings make the same claim about the same file: the same path and normalized
/// text. The line can differ, because a later change can move the text.
pub(crate) fn same_claim(one: &Finding, other: &Finding) -> bool {
    one.path == other.path && normalized(&one.text) == normalized(&other.text)
}
/// The order in which a merged finding keeps a tag: `sensitive`, then `hard-to-undo`, then the rest.
fn tag_rank(tag: adlc_evidence::review_tags::ReviewTag) -> u8 {
    use adlc_evidence::review_tags::ReviewTag;
    match tag {
        ReviewTag::Sensitive => 0,
        ReviewTag::HardToUndo => 1,
        ReviewTag::Contract => 2,
    }
}
/// Merge findings with the same path, line and normalized text into the first of them.
/// The merged finding keeps the highest severity, the first risk kind and one tag
/// (`sensitive`, `hard-to-undo`, then `contract`) from sources that may tag. It lists every
/// other source in `merged`. Order and all other findings stay as given.
pub fn merge_duplicates(findings: Vec<Finding>) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::with_capacity(findings.len());
    let mut keys: Vec<(String, u32, String)> = Vec::with_capacity(findings.len());
    for mut finding in findings {
        let tag = finding.eligible_tag();
        let key = (
            finding.path.clone(),
            finding.line,
            normalized(&finding.text),
        );
        match keys.iter().position(|k| k == &key) {
            Some(at) => {
                let first = &mut out[at];
                first.severity = first.severity.max(finding.severity);
                if first.risk.is_none() {
                    first.risk = finding.risk;
                }
                if let Some(tag) = tag
                    && first.tag.is_none_or(|kept| tag_rank(tag) < tag_rank(kept))
                {
                    first.tag = Some(tag);
                }
                first.merged.push(Source {
                    id: finding.id,
                    reviewer: finding.reviewer,
                });
                first.merged.extend(finding.merged);
            }
            None => {
                keys.push(key);
                finding.tag = tag;
                out.push(finding);
            }
        }
    }
    out
}
/// Check the original JSON too: a Value discards duplicate fields and can hide
/// text that would otherwise be refused in a committed harness answer.
pub fn validate_reply_bytes(bytes: &[u8]) -> Result<()> {
    serde_json::from_slice::<Reply>(bytes)
        .map(|_| ())
        .map_err(|_| {
            "Invalid reviewer reply. Retry this reviewer with the strict findings schema."
                .to_string()
        })
}
/// Check a harness reviewer's answer bytes. `Ok(true)` when the answer states that its review
/// finished, `Ok(false)` when it has a valid findings list without `"complete": true`.
pub fn validate_harness_reply_bytes(bytes: &[u8]) -> Result<bool> {
    serde_json::from_slice::<HarnessReply>(bytes)
        .map(|reply| reply.complete == Some(true))
        .map_err(|_| {
            "Invalid reviewer reply. Retry this reviewer with the strict findings schema."
                .to_string()
        })
}
pub fn parse_reply(value: &Value, packet: &Packet, reviewer: &str) -> Result<Vec<Finding>> {
    let reply: Reply = serde_json::from_value(value.clone()).map_err(|_| {
        "Invalid reviewer reply. Retry this reviewer with the strict findings schema.".to_string()
    })?;
    reply.findings.into_iter().enumerate().map(|(i, f)| {
        if f.text.trim().is_empty() || !packet.files.iter().any(|file| file.path == f.path && file.changed_lines.contains(&f.line)) {
            return Err("A finding does not cite a changed line or deletion anchor. Retry this reviewer with changed paths and their listed lines only.".into());
        }
        Ok(Finding { id: format!("R{}-{reviewer}-{}", packet.round, i+1), reviewer: reviewer.into(), severity: f.severity, path: f.path, line: f.line, text: crate::scrub::evidence_text(&scrub(&f.text)), problem: f.problem.as_deref().and_then(short_text), impact: f.impact.as_deref().and_then(short_text), fix: f.fix.as_deref().and_then(short_text), risk: f.risk.as_deref().and_then(risk_kind), tag: f.tag.filter(|_| reviewer != UNTAGGED_REVIEWER && reviewer != crate::fix_review::ROLE), merged: vec![] })
    }).collect()
}
/// The removal confirmations of a reviewer answer. Only the `tests` reviewer confirms removals,
/// and only when its packet lists them.
pub fn parse_confirmations(
    value: &Value,
    packet: &Packet,
    reviewer: &str,
) -> Result<Vec<adlc_packs::test_removal::Confirmation>> {
    let reply: Reply = serde_json::from_value(value.clone()).map_err(|_| {
        "Invalid reviewer reply. Retry this reviewer with the strict findings schema.".to_string()
    })?;
    let mut confirmations = reply.removal_confirmations.unwrap_or_default();
    if !packet.has_branch_test_removals() {
        if !confirmations.is_empty() && reviewer == "tests" {
            return Err(
                "This packet has no `branchTestRemovals`, so `removalConfirmations` must be omitted. Rewrite the answer with only the findings.".into(),
            );
        }
        return Ok(Vec::new());
    }
    if reviewer != "tests" {
        if !confirmations.is_empty() {
            return Err(
                "Only the `tests` reviewer confirms a branch test removal. Omit `removalConfirmations`.".into(),
            );
        }
        return Ok(Vec::new());
    }
    for entry in &mut confirmations {
        entry.path = entry.path.trim().to_owned();
        entry.test = entry.test.trim().to_owned();
        entry.reason = crate::scrub::evidence_text(&scrub(&entry.reason));
    }
    adlc_packs::test_removal::validate_confirmations(&confirmations, packet.branch_test_removals())
        .map_err(|error| {
            format!(
                "{error} Rewrite the answer with one `removalConfirmations` entry for each removal."
            )
        })?;
    Ok(confirmations)
}
/// The `passOnBaseClasses` of a `tests` reviewer answer, when its packet lists
/// `passOnBaseFiles`. Other reviewers and packets must omit the field. An absent field or a
/// file with no entry means the reviewer gave no class for that file.
pub fn parse_pass_classes(
    value: &Value,
    packet: &Packet,
    reviewer: &str,
) -> Result<Vec<crate::pass_on_base::ClassEntry>> {
    let reply: Reply = serde_json::from_value(value.clone()).map_err(|_| {
        "Invalid reviewer reply. Retry this reviewer with the strict findings schema.".to_string()
    })?;
    let mut entries = reply.pass_on_base_classes.unwrap_or_default();
    crate::pass_on_base::validate_classes(&mut entries, packet.pass_on_base_files(), reviewer)?;
    Ok(entries)
}
/// The tests reviewer's verdict on the plan's named behaviours, when its packet carries
/// `keptBehaviours`. Other reviewers and packets omit both fields.
pub fn parse_preserved(
    value: &Value,
    packet: &Packet,
    reviewer: &str,
) -> Result<(Vec<adlc_evidence::PreservedBehaviour>, Option<bool>)> {
    let reply: Reply = serde_json::from_value(value.clone()).map_err(|_| {
        "Invalid reviewer reply. Retry this reviewer with the strict findings schema.".to_string()
    })?;
    let behaviours = reply.preserved_behaviours;
    let weakened = reply.test_weakened;
    let expected = packet.kept_behaviours();
    if reviewer != "tests" {
        if behaviours.as_ref().is_some_and(|list| !list.is_empty()) || weakened.is_some() {
            return Err(
                "Only the `tests` reviewer reports `preservedBehaviours` and `testWeakened`. Omit them."
                    .into(),
            );
        }
        return Ok((Vec::new(), None));
    }
    if expected.is_empty() {
        if behaviours.as_ref().is_some_and(|list| !list.is_empty()) || weakened.is_some() {
            return Err(
                "This packet has no `keptBehaviours`, so omit `preservedBehaviours` and `testWeakened`."
                    .into(),
            );
        }
        return Ok((Vec::new(), None));
    }
    let Some(test_weakened) = weakened else {
        return Err(
            "Set `testWeakened` to true when any test was weakened, or false when none was.".into(),
        );
    };
    let Some(mut behaviours) = behaviours else {
        return Err(
            "Set `preservedBehaviours` to one `{behaviour, preserved}` entry for each `keptBehaviours` string."
                .into(),
        );
    };
    for entry in &mut behaviours {
        entry.behaviour = entry.behaviour.trim().to_owned();
        if entry.behaviour.is_empty() {
            return Err("Each `preservedBehaviours` entry needs a nonblank `behaviour`.".into());
        }
    }
    if behaviours.len() != expected.len()
        || expected.iter().any(|want| {
            behaviours
                .iter()
                .filter(|entry| entry.behaviour == want.trim())
                .count()
                != 1
        })
    {
        return Err(
            "Set one `preservedBehaviours` entry for each exact `keptBehaviours` string, with no other entries."
                .into(),
        );
    }
    Ok((behaviours, Some(test_weakened)))
}
pub fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["findings"],
        "properties": {
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["severity", "path", "line", "text", "problem", "impact", "fix", "risk"],
                    "properties": {
                        "severity": {
                            "type": "string",
                            "enum": ["low", "medium", "high", "critical"],
                            "description": SEVERITY_RULE
                        },
                        "path": {"type": "string"},
                        "line": {
                            "type": "integer",
                            "minimum": 1,
                            "description": DELETION_RULE
                        },
                        "text": {
                            "type": "string",
                            "description": "The full finding, for agents that fix or check it."
                        },
                        "problem": {"type": "string", "description": PROBLEM_RULE},
                        "impact": {"type": "string", "description": IMPACT_RULE},
                        "fix": {"type": "string", "description": SHORT_FIX_RULE},
                        "risk": {
                            "type": ["string", "null"],
                            "description": RISK_RULE
                        },
                        "tag": {
                            "type": ["string", "null"],
                            "enum": ["sensitive", "contract", "hard-to-undo", null],
                            "description": "Set only for the risk of the product change, never for a missing or weak test: sensitive for a security or privacy change, contract for a public contract change, or hard-to-undo for a change that is hard to reverse. Otherwise omit the tag or use null."
                        }
                    }
                }
            },
            "removalConfirmations": {
                "type": "array",
                "description": "The tests reviewer only, and only when `branchTestRemovals` is present: one confirmation per entry with path, test, confirmed and the reason coverage stays.",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["path", "test", "confirmed", "reason"],
                    "properties": {
                        "path": {"type": "string"},
                        "test": {"type": "string"},
                        "confirmed": {"type": "boolean"},
                        "reason": {"type": "string"}
                    }
                }
            },
            "passOnBaseClasses": {
                "type": "array",
                "description": "The tests reviewer only, and only when `passOnBaseFiles` is present: an optional class for each changed test file whose branch tests pass on the run base.",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["path", "class"],
                    "properties": {
                        "path": {"type": "string"},
                        "class": {
                            "type": "string",
                            "enum": ["preserves-behaviour", "behaviour-already-on-base", "weak", "duplicate", "incorrect", "other"]
                        }
                    }
                }
            },
            "preservedBehaviours":{"type":"array","description":"The tests reviewer only, and only when `keptBehaviours` is present: one entry per named behaviour, stating whether the change keeps it.","items":{"type":"object","additionalProperties":false,"required":["behaviour","preserved"],"properties":{"behaviour":{"type":"string"},"preserved":{"type":"boolean"}}}},"testWeakened":{"type":["boolean","null"],"description":"The tests reviewer only, and only when `keptBehaviours` is present: true when any test was weakened or made to pass without checking the behavior, otherwise false."}
        }
    })
}
/// The schema of a harness reviewer's answer: the findings schema with a required
/// `complete` that must be true.
pub fn harness_schema() -> Value {
    let mut schema = schema();
    schema["required"] = json!(["findings", "complete"]);
    schema["properties"]["complete"] =
        json!({"type":"boolean","const":true,"description":COMPLETE_RULE});
    schema
}

#[cfg(test)]
mod short_text_tests {
    use super::*;

    #[test]
    fn a_short_field_is_one_line_cut_best_effort() {
        let long_sentences = format!(
            "{} {}",
            "The first sentence is long enough to be a good short form.",
            "second part runs on ".repeat(12)
        );
        let one_long_run = "word ".repeat(60);
        for (name, text, want) in [
            ("blank", "  \n ", None),
            (
                "one line",
                "A  plain\n sentence.",
                Some("A plain sentence."),
            ),
            ("control bytes", "A\u{7}b\tc", Some("A b c")),
            (
                "cut at the last whole sentence",
                long_sentences.as_str(),
                Some("The first sentence is long enough to be a good short form."),
            ),
        ] {
            assert_eq!(short_text(text).as_deref(), want, "{name}");
        }
        let cut = short_text(&one_long_run).unwrap();
        assert!(
            cut.ends_with('…') && cut.chars().count() <= MAX_SHORT_CHARS,
            "{cut}"
        );
    }
}
