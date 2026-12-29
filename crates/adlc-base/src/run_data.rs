//! Run-local data names and the run record's folded files (contract 9.2).
use std::path::Path;

/// The trusted base and verified ticket of a change.
#[derive(Clone, Copy)]
pub struct Change<'a> {
    pub base: &'a str,
    pub run: &'a str,
}

/// Whether a raw changed entry is data belonging only to the run folder `folder`.
///
/// `folder` is the run's verified folder name under `.adlc/changes/` (contract §2, "Run folders").
pub fn exempt(folder: &str, path: &[u8], old: &[u8], new: &[u8], paths: &[Vec<u8>]) -> bool {
    if !safe_ticket(folder)
        || ![old, new]
            .iter()
            .all(|m| *m == b"000000" || *m == b"100644")
    {
        return false;
    }
    let Some(rest) = path.strip_prefix(b".adlc/changes/".as_slice()) else {
        return false;
    };
    let Ok(rest) = std::str::from_utf8(rest) else {
        return false;
    };
    let Some((entry_folder, file)) = rest.split_once('/') else {
        return false;
    };
    if entry_folder != folder {
        return false;
    }
    listed(file)
        && !paths.iter().any(|other| {
            other
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with(b"/"))
        })
}

/// ADLC-owned record of a run's decisions. Only ADLC writes it.
pub const RUN_RECORD: &str = "run-record.json";

/// The exact run-folder names omitted from a change's patch id.
pub fn listed(file: &str) -> bool {
    const NAMES: &[&str] = &[
        "ticket.json",
        "spec.md",
        "practices.json",
        "questions.json",
        RUN_RECORD,
        "mutation.json",
        "review-verdicts.json",
        "second-opinion-verdicts.json",
        "review-fixes.json",
        "second-opinion-fixes.json",
        "premortem.json",
        "premortem-cover.json",
        "test-removals.json",
    ];
    if NAMES.contains(&file) {
        return true;
    }
    // A review eval answer in a run. Its number is never used twice in a run.
    if let Some(digits) = file
        .strip_prefix("review-eval-")
        .and_then(|name| name.strip_suffix(".json"))
    {
        return digits
            .parse::<u16>()
            .is_ok_and(|n| n >= 1 && n.to_string() == digits);
    }
    let Some((digits, id)) = file
        .strip_prefix("review-r")
        .and_then(|name| name.strip_suffix(".json"))
        .and_then(|name| name.split_once('-'))
    else {
        return false;
    };
    // State::round in adlc-review is u8. Owner grants can reach its full range,
    // beyond the configured limit. Canonical decimal keeps this an exact finite set.
    let fix_pass = id
        .strip_prefix("review-fix")
        .or_else(|| id.strip_prefix("second-opinion-fix"))
        .is_some_and(|pass| {
            pass.parse::<u8>()
                .is_ok_and(|n| n >= 1 && n.to_string() == pass)
        });
    digits
        .parse::<u8>()
        .is_ok_and(|round| round >= 1 && round.to_string() == digits)
        && (practice_reviewer(id)
            || fix_pass
            || [
                "accessibility",
                "contract",
                "correctness",
                "security",
                "spec-diff",
                "tests",
                "second-opinion",
                "dismissal",
            ]
            .contains(&id))
}

/// Whether `part` is a pack id or a practice id: 1 to 32 characters of `a-z`, `0-9` and `-`,
/// starting with a letter.
pub fn id_part_valid(part: &str) -> bool {
    (1..=32).contains(&part.len())
        && part.starts_with(|c: char| c.is_ascii_lowercase())
        && part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `id` is the id of a practice reviewer: `<pack id>.<practice id>`. No built-in
/// reviewer id holds a `.`.
pub fn practice_reviewer(id: &str) -> bool {
    id.split_once('.')
        .is_some_and(|(pack, practice)| id_part_valid(pack) && id_part_valid(practice))
}

/// The run files that stay on the branch after a finish. ADLC takes every other listed
/// step file at `done` and stores it in run state and on the evidence ref (contract §7.2,
/// "Folded run files").
pub const KEPT: &[&str] = &["ticket.json", "spec.md", "practices.json"];

/// The key of the run record that holds the folded run files, by file name.
pub const FOLDED_KEY: &str = "runFiles";

/// Whether `done` takes `file` from the working tree into run state and the evidence ref.
pub fn folds(file: &str) -> bool {
    listed(file) && !KEPT.contains(&file) && file != RUN_RECORD
}

/// The evidence name that a statement carries for the run file `file`.
pub fn evidence_name(file: &str) -> String {
    format!("run-file:{file}")
}

/// Whether `file` is a reviewer answer whose only content is that the reviewer finished with no
/// findings. It stays on the evidence ref only and is left out of the run record.
pub fn clean_reviewer_answer(file: &str, bytes: &[u8]) -> bool {
    if !file.starts_with("review-r") {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|value| value["findings"].as_array().map(Vec::is_empty))
        .unwrap_or(false)
}

/// The value that a folded run file keeps in the record. JSON text keeps its value; other text
/// keeps a string. `None` for an empty file: no text, or a JSON value that holds nothing, such
/// as `{"items":[]}`. The record never keeps an empty file.
pub fn folded_value(bytes: &[u8]) -> Option<serde_json::Value> {
    let value = match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(value) => value,
        Err(_) => {
            let text = String::from_utf8_lossy(bytes);
            return (!text.trim().is_empty()).then(|| serde_json::Value::String(text.into_owned()));
        }
    };
    (!empty(&value)).then_some(value)
}

fn empty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::String(text) => text.trim().is_empty(),
        serde_json::Value::Array(items) => items.is_empty(),
        // An object holds nothing when each value is empty. A field such as `schema` alone does
        // not count as content.
        serde_json::Value::Object(map) => map
            .iter()
            .all(|(key, value)| key == "schema" || empty(value)),
        _ => false,
    }
}

/// Reads run file `name` of the run folder `folder_dir` in a checkout. When the file is absent,
/// it reads the copy that the finish folded into the folder's run record. `None` when
/// neither holds it.
pub fn read_run_file(folder_dir: &Path, name: &str) -> Option<Vec<u8>> {
    match std::fs::read(folder_dir.join(name)) {
        Ok(bytes) => Some(bytes),
        Err(_) => folded(folder_dir, name),
    }
}

/// The copy of run file `name` that the run record in `folder_dir` holds. `None` when the
/// record is absent, unreadable, or holds no such file.
pub fn folded(folder_dir: &Path, name: &str) -> Option<Vec<u8>> {
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder_dir.join(RUN_RECORD)).ok()?).ok()?;
    match record.get(FOLDED_KEY)?.get(name)? {
        serde_json::Value::String(text) => Some(text.clone().into_bytes()),
        value => serde_json::to_vec(value).ok(),
    }
}

/// The broader signals-only file-name rule, without a run or mode exemption.
pub fn data_name(file: &str) -> bool {
    let folded: String = file
        .chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect();
    !file.contains('/')
        && (file.ends_with(".json") || file.ends_with(".md"))
        && !["agents.md", "agent.md", "claude.md", "gemini.md"].contains(&folded.as_str())
}

/// Whether `run` is a nonempty run-folder name of letters, digits and `-`.
pub fn safe_ticket(run: &str) -> bool {
    !run.is_empty() && run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
