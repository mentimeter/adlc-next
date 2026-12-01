//! Low review findings that the run keeps for the owner as follow-ups
//! (contract 6, "Review: rounds").
use serde_json::{Value, json};
use std::path::Path;

/// The run's follow-ups, `review` first, as `{step, reviewer, path, line, text}`.
pub(crate) fn list(dir: &Path) -> Vec<Value> {
    adlc_review::state::follow_ups(dir)
        .into_iter()
        .map(|(step, f)| {
            json!({
                "step": step,
                "reviewer": f.reviewer,
                "path": f.path,
                "line": f.line,
                "text": f.text,
            })
        })
        .collect()
}

/// The follow-ups as one numbered sentence for an instruction, after `lead`.
/// `None` when the run has none.
pub(crate) fn sentence(dir: &Path, lead: &str) -> Option<String> {
    let items = adlc_review::state::follow_ups(dir)
        .into_iter()
        .enumerate()
        .map(|(i, (step, f))| {
            format!(
                "{}. `{}:{}` ({step}, {}): {}",
                i + 1,
                f.path,
                f.line,
                f.reviewer,
                f.text.trim()
            )
        })
        .collect::<Vec<_>>();
    (!items.is_empty()).then(|| format!("{lead} {}", items.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, reviewer: &str, text: &str) {
        let value = json!([{
            "id": format!("R1-{reviewer}-1"), "reviewer": reviewer, "severity": "low",
            "path": "src/lib.rs", "line": 3, "text": text,
        }]);
        std::fs::write(dir.join(name), value.to_string()).unwrap();
    }

    #[test]
    fn lists_review_then_second_opinion_follow_ups() {
        let dir = crate::testutil::temp_dir("follow-ups-list");
        write(
            &dir,
            "second-opinion-follow-ups.json",
            "second-opinion",
            "Name the limit.",
        );
        write(
            &dir,
            "review-follow-ups.json",
            "correctness",
            "Rename the helper.",
        );
        assert_eq!(
            list(&dir),
            json!([
                {"step":"review","reviewer":"correctness","path":"src/lib.rs","line":3,"text":"Rename the helper."},
                {"step":"second-opinion","reviewer":"second-opinion","path":"src/lib.rs","line":3,"text":"Name the limit."},
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        assert_eq!(
            sentence(&dir, "Follow-ups:").unwrap(),
            "Follow-ups: 1. `src/lib.rs:3` (review, correctness): Rename the helper. 2. `src/lib.rs:3` (second-opinion, second-opinion): Name the limit."
        );
    }

    #[test]
    fn no_file_or_an_empty_list_gives_no_sentence() {
        let dir = crate::testutil::temp_dir("follow-ups-none");
        assert!(list(&dir).is_empty());
        assert_eq!(sentence(&dir, "Follow-ups:"), None);
        std::fs::write(dir.join("review-follow-ups.json"), "[]").unwrap();
        assert_eq!(sentence(&dir, "Follow-ups:"), None);
    }
}
