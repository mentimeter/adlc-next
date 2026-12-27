//! Repository settings requests from the dashboard.
//!
//! The dashboard's repository settings page asks for a change to `.adlc/config.json` with
//! one fixed request text and a JSON merge patch. That request changes only the file that a
//! person edited and previewed, so it keeps the minimal path and a person reviews the pull
//! request.

use crate::{Diff, Status};
use serde_json::Value;

const PREFIX: &str = "Update .adlc/config.json in ";
const MIDDLE: &str = " by merging exactly this change, as a JSON merge patch: a null removes the key. Change nothing else.";

/// The request text that the dashboard sends for a repository settings patch.
pub fn text(name: &str, patch: &Value) -> String {
    format!(
        "{PREFIX}{name}{MIDDLE}\n\n```json\n{}\n```",
        serde_json::to_string_pretty(patch).unwrap_or_else(|_| patch.to_string())
    )
}

/// Whether `text` is a repository settings request with a JSON object patch.
pub fn is_request(text: &str) -> bool {
    request_patch(text).is_some()
}

/// The merge patch of a repository settings request, when `text` has the exact form that
/// [`text`] writes.
fn request_patch(text: &str) -> Option<Value> {
    let rest = text.strip_prefix(PREFIX)?;
    let (name, rest) = rest.split_once(MIDDLE)?;
    if name.trim().is_empty() || name.contains(['\r', '\n']) {
        return None;
    }
    let rest = rest
        .strip_prefix("\n\n```json\n")
        .or_else(|| rest.strip_prefix("\r\n\r\n```json\r\n"))?;
    let body = rest
        .strip_suffix("\n```")
        .or_else(|| rest.strip_suffix("\r\n```"))?;
    let patch: Value = serde_json::from_str(body).ok()?;
    patch.is_object().then_some(patch)
}

/// Whether `diff` changes only `.adlc/config.json`, as a modified regular text file, and
/// recognized files of this run's own folder. Such a diff raises no signal for a repository
/// settings request.
pub fn changes_only_config(diff: &Diff, folder: &str) -> bool {
    if folder.is_empty()
        || !folder
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return false;
    }
    let run_prefix = format!(".adlc/changes/{folder}/");
    let mut has_config = false;
    for file in &diff.files {
        if file.binary
            || file.mode_changed
            || file.symlink_changed
            || file.old_link
            || file.new_link
            || matches!(file.status, Status::ModeOnly | Status::Renamed { .. })
        {
            return false;
        }
        if file.path == ".adlc/config.json" {
            let valid_status = match file.status {
                Status::Added => file.old.is_none(),
                Status::Modified => file.old.is_some(),
                _ => false,
            };
            if !valid_status || file.new.is_none() {
                return false;
            }
            has_config = true;
        } else if !file
            .path
            .strip_prefix(&run_prefix)
            .is_some_and(adlc_evidence::run_data::listed)
        {
            return false;
        }
    }
    has_config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileChange, Status};
    use serde_json::json;

    fn file(path: &str, status: Status) -> FileChange {
        FileChange {
            path: path.into(),
            status,
            old: Some("{}".into()),
            new: Some("{\"humanGates\":{\"level\":\"standard\"}}".into()),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        }
    }

    fn diff(files: Vec<FileChange>) -> Diff {
        Diff {
            files,
            ..Diff::default()
        }
    }

    #[test]
    fn the_dashboard_text_is_a_request_and_any_other_text_is_not() {
        let patch = json!({"humanGates": {"level": "standard"}});
        let request = text("demo", &patch);
        assert!(is_request(&request), "{request}");
        assert!(!is_request(
            "Please edit `.adlc/config.json` in demo to set the human gates level to standard."
        ));
        assert!(!is_request(&text("demo", &json!([{"level": "standard"}]))));
        assert!(!is_request(&format!("{request}\nMore text.")));
        assert!(!is_request(&request.replace("```json", "```json\n{}")));
    }

    #[test]
    fn only_a_config_file_and_the_runs_own_files_qualify() {
        assert!(changes_only_config(
            &diff(vec![
                file(".adlc/config.json", Status::Modified),
                file(".adlc/changes/run-1/spec.md", Status::Added),
            ]),
            "run-1"
        ));
        assert!(!changes_only_config(&diff(vec![]), "run-1"));
        let mut added = file(".adlc/config.json", Status::Added);
        added.old = None;
        assert!(changes_only_config(&diff(vec![added]), "run-1"));
        assert!(!changes_only_config(
            &diff(vec![file(".adlc/config.json", Status::Deleted)]),
            "run-1"
        ));
        assert!(!changes_only_config(
            &diff(vec![
                file(".adlc/config.json", Status::Modified),
                file("README.md", Status::Modified),
            ]),
            "run-1"
        ));
        assert!(!changes_only_config(
            &diff(vec![
                file(".adlc/config.json", Status::Modified),
                file(".adlc/changes/run-2/spec.md", Status::Added),
            ]),
            "run-1"
        ));
        let mut changed_mode = file(".adlc/config.json", Status::Modified);
        changed_mode.mode_changed = true;
        assert!(!changes_only_config(&diff(vec![changed_mode]), "run-1"));
    }
}
