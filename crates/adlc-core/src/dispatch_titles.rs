//! The titles of the dispatches that the core gave out, by brief (contract 7.2, "Packet field:
//! `dispatch`"). The guard reads them back when the agent starts a subagent with a brief that
//! the core wrote, so the subagent gets the core's title whatever description the agent chose.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The most titles that the folder keeps. The oldest go first.
const KEEP: usize = 256;

fn folder(common_dir: &Path) -> PathBuf {
    common_dir.join("adlc-next").join("dispatch-titles")
}

/// The file name of a brief: the first 32 hex digits of the SHA-256 of its trimmed text.
fn key(brief: &str) -> String {
    adlc_evidence::lower_hex(&Sha256::digest(brief.trim().as_bytes()))[..32].to_string()
}

/// Each dispatch in `reply` with a brief and a title: in `dispatch`, `dispatches` or
/// `refusal.dispatch`, at any depth.
fn dispatches(reply: &Value, found: &mut Vec<(String, String)>) {
    match reply {
        Value::Object(object) => {
            if let (Some(Value::String(brief)), Some(Value::String(title))) =
                (object.get("brief"), object.get("title"))
                && !brief.trim().is_empty()
                && !title.trim().is_empty()
            {
                found.push((brief.clone(), title.clone()));
            }
            object.values().for_each(|value| dispatches(value, found));
        }
        Value::Array(values) => values.iter().for_each(|value| dispatches(value, found)),
        _ => {}
    }
}

/// Whether `reply` holds a dispatch with a brief and a title.
pub(crate) fn has_any(reply: &Value) -> bool {
    let mut found = Vec::new();
    dispatches(reply, &mut found);
    !found.is_empty()
}

/// Keep the title of each dispatch in `reply`. A title is only a label, so a failed write
/// changes nothing else: the subagent then keeps the agent's description.
pub(crate) fn remember(common_dir: &Path, reply: &Value) {
    let mut found = Vec::new();
    dispatches(reply, &mut found);
    if found.is_empty() {
        return;
    }
    let dir = folder(common_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (brief, title) in &found {
        let _ = adlc_evidence::write_atomic(&dir.join(key(brief)), title.as_bytes());
    }
    prune(&dir);
}

/// Remove the oldest titles beyond [`KEEP`].
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    if files.len() <= KEEP {
        return;
    }
    files.sort();
    for (_, path) in &files[..files.len() - KEEP] {
        let _ = std::fs::remove_file(path);
    }
}

/// The title of the dispatch whose brief is `prompt`, when the core gave one out.
pub(crate) fn title_for(common_dir: &Path, prompt: &str) -> Option<String> {
    if prompt.trim().is_empty() {
        return None;
    }
    let title = std::fs::read_to_string(folder(common_dir).join(key(prompt))).ok()?;
    // The core writes one short line. Anything else is not its title.
    (!title.trim().is_empty()
        && !title.contains(['\n', '\r'])
        && title.chars().count() <= crate::session_title::CHILD_WIDTH)
        .then_some(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_brief_that_the_core_gave_out_reads_back_its_title() {
        let dir = std::env::temp_dir().join(format!("adlc-dispatch-titles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        remember(
            &dir,
            &json!({
                "dispatch": {"role": "planner", "brief": "Write the plan.", "title": "P1 Plan · Write plan"},
                "refusal": {"dispatch": {"role": "judge", "brief": "Read the packet.", "title": "P0 Triage · Triage request"}},
                "dispatches": [{"role": "reviewer.security", "brief": "Review.", "title": "P5 Review · Security"}],
            }),
        );
        for (prompt, expected) in [
            ("Write the plan.", Some("P1 Plan · Write plan")),
            ("  Write the plan.\n", Some("P1 Plan · Write plan")),
            ("Read the packet.", Some("P0 Triage · Triage request")),
            ("Review.", Some("P5 Review · Security")),
            ("Write the plan. And more.", None),
            ("", None),
        ] {
            assert_eq!(title_for(&dir, prompt).as_deref(), expected, "{prompt}");
        }
        std::fs::write(folder(&dir).join(key("Odd.")), "two\nlines").unwrap();
        assert_eq!(title_for(&dir, "Odd."), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
