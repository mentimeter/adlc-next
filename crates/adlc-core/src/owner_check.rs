//! The check that a relayed plan-approval answer holds the owner's own words (contract §7.1,
//! "The owner check of a relayed answer"). Under Claude Code, the core reads the texts that the
//! person typed in the chat that holds the run. A relayed `reply` that is in none of them is
//! refused. A harness that gives no such texts keeps the relay rule: the answer counts, and the
//! record marks it as not verified.
use crate::{git::Repo, refusal::Refusal, state::RunState};

/// What the owner check found for a relayed answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnerCheck {
    /// The owner's messages hold the relayed words.
    Verified,
    /// The core could not read the owner's messages. The reason says why.
    NotVerified(String),
}

impl OwnerCheck {
    /// The value of `ownerCheck` in the log and the approval record.
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::NotVerified(_) => "not-verified",
        }
    }
}

/// Checks the relayed `reply` of the run's owner against the texts that the person typed in
/// the chat that holds the run.
pub(crate) fn check(repo: &Repo, st: &RunState, reply: &str) -> Result<OwnerCheck, Refusal> {
    if st.harness_name.as_deref() != Some(crate::claude_code::HARNESS) {
        return Ok(OwnerCheck::NotVerified(
            "the harness sends no owner messages".into(),
        ));
    }
    let texts = match crate::claude_code::recorded_owner_texts(&repo.common_dir, &st.session) {
        Ok(texts) => texts,
        Err(why) => return Ok(OwnerCheck::NotVerified(why)),
    };
    decide(reply, &texts)
}

/// The owner check of `reply` against the owner's `texts`.
pub(crate) fn decide(reply: &str, texts: &[String]) -> Result<OwnerCheck, Refusal> {
    let words = normal(reply);
    if words.is_empty() {
        return Ok(OwnerCheck::NotVerified("the relay holds no words".into()));
    }
    if texts.iter().any(|text| normal(text).contains(&words)) {
        return Ok(OwnerCheck::Verified);
    }
    Err(Refusal::new(
        "relay-not-owner",
        "The relayed words are not in any message that the owner typed in this chat, so nothing was recorded.",
        "Relay the owner's own words exactly as they wrote them, or show the approval request again and let the owner answer it.",
    ))
}

/// Lower-case words with single spaces and no punctuation at either end, so a relay may
/// quote a part of a message.
fn normal(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{OwnerCheck, decide};

    #[test]
    fn a_relayed_answer_counts_only_with_the_owners_words() {
        let texts = vec![
            "Looks good.\nApprove it, the plan is fine.".to_string(),
            "Please keep the CSV export too".to_string(),
        ];
        // (relayed reply, result: Some(true) verified, Some(false) not verified, None refused)
        let rows = [
            ("Approve it, the plan is fine.", Some(true)),
            ("approve   it, the plan is fine", Some(true)),
            ("keep the CSV export too", Some(true)),
            ("Change: drop the CSV export", None),
            ("change", None),
            ("  ", Some(false)),
        ];
        for (reply, want) in rows {
            let got = decide(reply, &texts)
                .ok()
                .map(|check| check == OwnerCheck::Verified);
            assert_eq!(got, want, "{reply}");
        }
    }
}
