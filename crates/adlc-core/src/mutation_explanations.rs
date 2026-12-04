//! Surviving mutants that the last passing mutation accepted on a written reason, kept
//! for the owner (contract 6, "Mutation: explained survivors").
use serde_json::{Value, json};
use std::path::Path;

/// The run's explained survivors as `{mutant, path, line, original, replacement, reason}`.
/// Each text field is scrubbed like other text that the core shows. An agent wrote the text,
/// so control, zero-width and bidirectional characters show as escapes: the text cannot hide
/// or repaint what the owner reads. Status, the finished packet and the instructions all
/// read this list.
pub(crate) fn list(dir: &Path) -> Vec<Value> {
    let text = |entry: &Value, key: &str| {
        crate::remote_decision::escaped(&adlc_review::scrub::scrub(
            entry[key].as_str().unwrap_or(""),
        ))
    };
    adlc_packs::mutation::explained_survivors(dir)
        .iter()
        .map(|entry| {
            json!({
                "mutant": text(entry, "mutant"),
                "path": text(entry, "path"),
                "line": entry["line"].as_u64().unwrap_or(0),
                "original": text(entry, "original"),
                "replacement": text(entry, "replacement"),
                "reason": text(entry, "reason"),
            })
        })
        .collect()
}

/// The explained survivors as one numbered sentence for an instruction, after `lead`.
/// `None` when the run has none.
pub(crate) fn sentence(dir: &Path, lead: &str) -> Option<String> {
    let items = list(dir)
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            // One entry is one line of the instruction.
            let text = |key: &str| entry[key].as_str().unwrap_or("").trim().replace('\n', " ");
            format!(
                "{}. `{}:{}` (`{}` to `{}`): {}",
                i + 1,
                text("path"),
                entry["line"],
                text("original"),
                text("replacement"),
                text("reason")
            )
        })
        .collect::<Vec<_>>();
    (!items.is_empty()).then(|| format!("{lead} {}", items.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_saved_explanations_and_numbers_them_in_a_sentence() {
        let dir = crate::testutil::temp_dir("mutation-explanations");
        assert!(list(&dir).is_empty());
        assert_eq!(sentence(&dir, "Lead:"), None);
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        std::fs::write(
            dir.join("mutation/explained.json"),
            json!([{
                "mutant": "m1", "path": "src/lib.rs", "line": 3,
                "original": "<", "replacement": "<=", "reason": " The bound is never equal. ",
            }])
            .to_string(),
        )
        .unwrap();
        assert_eq!(list(&dir)[0]["path"], "src/lib.rs");
        assert_eq!(
            sentence(&dir, "Lead:").unwrap(),
            "Lead: 1. `src/lib.rs:3` (`<` to `<=`): The bound is never equal."
        );
    }

    #[test]
    fn hidden_characters_in_an_explanation_show_as_escapes_everywhere_the_owner_reads() {
        let dir = crate::testutil::temp_dir("mutation-explanations-hidden");
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        // A right-to-left override, a zero-width space, an escape character and a line break.
        let reason = "Safe\u{202E}egnahc on\u{200B}.\u{1b}[2K\nSecond line";
        std::fs::write(
            dir.join("mutation/explained.json"),
            json!([{
                "mutant": "m1", "path": "src/lib.rs", "line": 3,
                "original": "<\u{200B}", "replacement": "<=", "reason": reason,
            }])
            .to_string(),
        )
        .unwrap();
        let listed = list(&dir);
        assert_eq!(
            listed[0]["reason"],
            "Safe\\u{202E}egnahc on\\u{200B}.\\u{001B}[2K\nSecond line"
        );
        assert_eq!(listed[0]["original"], "<\\u{200B}");
        let sentence = sentence(&dir, "Lead:").unwrap();
        assert!(
            !sentence
                .chars()
                .any(|c| matches!(c, '\u{202E}' | '\u{200B}' | '\u{1b}' | '\n')),
            "{sentence:?}"
        );
        assert!(
            sentence.ends_with("Safe\\u{202E}egnahc on\\u{200B}.\\u{001B}[2K Second line"),
            "{sentence:?}"
        );
    }
}
