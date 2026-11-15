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
pub const DELETION_RULE: &str = "For a deletion-only +N,0 hunk cite max(N,1) as its anchor line; for a deleted file cite line 1.";
pub const EARLIER_RULE: &str = "In a later round, `earlier` lists the paths this run changed before the fix. It holds the earlier diff of the frozen tests and of the files in `files` that the run had already changed; its line numbers are from before the fix. Round 1 reviewed them. Raise findings only on `files`, and do not report as missing a test or code that `earlier` holds.";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportedFinding {
    severity: Severity,
    path: String,
    line: u32,
    text: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    findings: Vec<ReportedFinding>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub id: String,
    pub reviewer: String,
    pub severity: Severity,
    pub path: String,
    pub line: u32,
    pub text: String,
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
pub fn parse_reply(value: &Value, packet: &Packet, reviewer: &str) -> Result<Vec<Finding>> {
    let reply: Reply = serde_json::from_value(value.clone()).map_err(|_| {
        "Invalid reviewer reply. Retry this reviewer with the strict findings schema.".to_string()
    })?;
    reply.findings.into_iter().enumerate().map(|(i, f)| {
        if f.text.trim().is_empty() || !packet.files.iter().any(|file| file.path == f.path && file.changed_lines.contains(&f.line)) {
            return Err("A finding does not cite a changed line or deletion anchor. Retry this reviewer with changed paths and their listed lines only.".into());
        }
        Ok(Finding { id: format!("R{}-{reviewer}-{}", packet.round, i+1), reviewer: reviewer.into(), severity: f.severity, path: f.path, line: f.line, text: crate::scrub::evidence_text(&scrub(&f.text)) })
    }).collect()
}
pub fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["findings"],"properties":{"findings":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["severity","path","line","text"],"properties":{"severity":{"type":"string","enum":["low","medium","high","critical"]},"path":{"type":"string"},"line":{"type":"integer","minimum":1,"description":DELETION_RULE},"text":{"type":"string"}}}}}})
}
