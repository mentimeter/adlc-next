//! Verifier-confirmed review finding tags recorded as signed evidence.
use serde::{Deserialize, Serialize};

pub const REVIEW_TAGS_EVIDENCE: &str = "review-tags";
pub const REVIEW_TAGS_SCHEMA: &str = "adlc.review-tags/1";
pub const MAX_REVIEW_TAG_REASON_CHARS: usize = 200;
/// Keep the serialized record below the gate's raw evidence limit.
pub const MAX_REVIEW_TAGS_BYTES: usize = 60 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewTag {
    Sensitive,
    Contract,
    HardToUndo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedReviewTag {
    pub id: String,
    pub tag: ReviewTag,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewTagsEvidence {
    pub schema: String,
    pub findings: Vec<ConfirmedReviewTag>,
}

impl ReviewTagsEvidence {
    /// Encode the sorted record within the gate's evidence limit, retaining at least one tag.
    /// When it is too large, the later entries are omitted.
    pub fn bounded_bytes(&mut self) -> Result<Vec<u8>, &'static str> {
        const ENCODE: &str = "Cannot encode review tags evidence. Retry done.";
        const TOO_LARGE: &str = "Cannot fit one confirmed finding in review tags evidence. Shorten its id and retry done.";
        self.findings
            .sort_by(|a, b| (&a.id, a.tag, &a.reason).cmp(&(&b.id, b.tag, &b.reason)));
        self.findings
            .dedup_by(|a, b| a.id == b.id && a.tag == b.tag);
        let empty = ReviewTagsEvidence {
            schema: self.schema.clone(),
            findings: Vec::new(),
        };
        let mut size = serde_json::to_vec(&empty).map_err(|_| ENCODE)?.len();
        let mut kept = 0;
        for finding in &self.findings {
            let entry_size = serde_json::to_vec(finding).map_err(|_| ENCODE)?.len();
            let next = size
                .saturating_add(entry_size)
                .saturating_add(usize::from(kept > 0));
            if next > MAX_REVIEW_TAGS_BYTES {
                break;
            }
            size = next;
            kept += 1;
        }
        if kept == 0 {
            return Err(TOO_LARGE);
        }
        self.findings.truncate(kept);
        let bytes = serde_json::to_vec(self).map_err(|_| ENCODE)?;
        if bytes.len() > MAX_REVIEW_TAGS_BYTES {
            return Err(TOO_LARGE);
        }
        Ok(bytes)
    }

    /// Check the record before using it as a signal source.
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != REVIEW_TAGS_SCHEMA {
            Some("it has an unknown schema")
        } else if self.findings.is_empty() {
            Some("it names no confirmed tags")
        } else if self.findings.iter().any(|finding| {
            finding.id.trim().is_empty()
                || finding.reason.trim().is_empty()
                || finding.reason.chars().count() > MAX_REVIEW_TAG_REASON_CHARS
        }) {
            Some("it has a finding without an id or a short reason")
        } else if !self
            .findings
            .windows(2)
            .all(|pair| (&pair[0].id, pair[0].tag) < (&pair[1].id, pair[1].tag))
        {
            Some("its findings are not sorted and unique")
        } else {
            None
        }
    }
}
