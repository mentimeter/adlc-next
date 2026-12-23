//! Names that an older core saved and this core no longer reads (contract §13, "Renamed saved
//! names").
//!
//! A rename of a saved field or signal id leaves runs that an older core saved under the old
//! name. Read as the new name, such a run looks like a normal run, and its ticket fails the
//! schema. So the core refuses it with `run-saved-names` before any check that reads the field,
//! and changes no file. The owner finishes the run with the build that started it, or stops it.

use crate::refusal::Refusal;
use crate::state::RunState;
use serde_json::Value;
use std::path::Path;

/// Where a renamed name is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A top-level key of the file.
    Key,
    /// The `id` of an entry in the file's `signals` list.
    SignalId,
}

/// One saved name that a rename replaced.
#[derive(Debug, Clone, Copy)]
pub struct Renamed {
    /// The run file: `state.json`, `signals.json` or `ticket.json`.
    pub file: &'static str,
    pub place: Place,
    pub old: &'static str,
    pub new: &'static str,
}

/// Every saved name that a rename replaced. A new rename of a saved name adds its rows here.
pub const RENAMED: &[Renamed] = &[
    Renamed {
        file: "state.json",
        place: Place::Key,
        old: "existingWork",
        new: "retroactive",
    },
    Renamed {
        file: "signals.json",
        place: Place::SignalId,
        old: "existing-work",
        new: "retroactive",
    },
    Renamed {
        file: "ticket.json",
        place: Place::Key,
        old: "existingWork",
        new: "retroactive",
    },
    Renamed {
        file: "ticket.json",
        place: Place::SignalId,
        old: "existing-work",
        new: "retroactive",
    },
];

/// The renamed names that `value`, the content of `file`, holds, as `file` `name` texts.
pub fn found_in(file: &str, value: &Value) -> Vec<String> {
    RENAMED
        .iter()
        .filter(|renamed| renamed.file == file)
        .filter(|renamed| match renamed.place {
            Place::Key => value.get(renamed.old).is_some(),
            Place::SignalId => value["signals"].as_array().is_some_and(|signals| {
                signals.iter().any(|signal| {
                    signal["id"].as_str() == Some(renamed.old)
                        || signal.as_str() == Some(renamed.old)
                })
            }),
        })
        .map(|renamed| format!("{file} `{}`", renamed.old))
        .collect()
}

/// The renamed signal ids in the checked evidence chain's signals.
pub fn found_in_chain(ids: &[String]) -> Vec<String> {
    RENAMED
        .iter()
        .filter(|renamed| renamed.place == Place::SignalId)
        .filter(|renamed| ids.iter().any(|id| id == renamed.old))
        .map(|renamed| format!("evidence `{}`", renamed.old))
        .fold(Vec::new(), |mut all, name| {
            if !all.contains(&name) {
                all.push(name);
            }
            all
        })
}

/// Refuses a run whose saved files hold a renamed name. Reads `state.json` and `signals.json`
/// in the run folder and the run's `ticket.json` in the worktree. Changes no file.
pub(crate) fn check(top: &Path, dir: &Path, st: &RunState) -> Result<(), Refusal> {
    let state = crate::writer::saved_state(&dir.join("state.json"));
    let mut found = Vec::new();
    for (file, value) in [
        ("state.json", state.clone()),
        ("signals.json", read_regular(&dir.join("signals.json"))),
        (
            "ticket.json",
            read_regular(&top.join(format!(".adlc/changes/{}/ticket.json", st.folder()))),
        ),
    ] {
        if let Some(value) = value {
            found.extend(found_in(file, &value));
        }
    }
    refuse_if_found(&st.run, state.as_ref(), found)
}

/// Refuses a run whose checked chain names a renamed signal id.
pub(crate) fn check_chain(dir: &Path, run: &str, ids: &[String]) -> Result<(), Refusal> {
    let state = crate::writer::saved_state(&dir.join("state.json"));
    refuse_if_found(run, state.as_ref(), found_in_chain(ids))
}

fn refuse_if_found(run: &str, state: Option<&Value>, found: Vec<String>) -> Result<(), Refusal> {
    if found.is_empty() {
        return Ok(());
    }
    let own = crate::writer::Writer::current();
    let writer = state
        .and_then(|state| state.get(crate::writer::FIELD))
        .and_then(crate::writer::Writer::from_json)
        .map_or_else(
            || "an older adlc-next".to_owned(),
            |writer| format!("adlc-next {}", writer.build),
        );
    Err(Refusal::new(
        "run-saved-names",
        format!(
            "Run {run} was saved by {writer} under names that this adlc-next {} no longer reads: {}. Existing work was renamed to retroactive mode, so this adlc-next cannot continue the run safely.",
            own.build,
            found.join(", ")
        ),
        "Nothing was changed. Do not rename the fields by hand: the ticket and the evidence are sealed. To finish the run, use the adlc-next build that started it. Otherwise ask the owner to stop the run with the `confirm` action, kind `stop`. Stopping keeps the commits, the run folder and the evidence. Then call start again: a new run checks the same commits.",
    )
    .agent_cannot_fix())
}

fn read_regular(path: &Path) -> Option<Value> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renamed_names_are_found_only_in_their_place() {
        let cases = [
            ("state.json", json!({"existingWork": {}}), 1),
            ("state.json", json!({"retroactive": {}}), 0),
            (
                "state.json",
                json!({"signals": [{"id": "existing-work"}]}),
                0,
            ),
            (
                "signals.json",
                json!({"signals": [{"id": "existing-work"}]}),
                1,
            ),
            (
                "signals.json",
                json!({"signals": [{"id": "retroactive"}]}),
                0,
            ),
            ("signals.json", json!({"existingWork": {}}), 0),
            (
                "ticket.json",
                json!({"existingWork": {}, "signals": [{"id": "existing-work"}]}),
                2,
            ),
            ("ticket.json", json!({"signals": ["existing-work"]}), 1),
            ("ticket.json", json!({"reason": "existing-work"}), 0),
        ];
        for (file, value, count) in cases {
            assert_eq!(found_in(file, &value).len(), count, "{file}: {value}");
        }
        assert_eq!(
            found_in_chain(&["existing-work".into(), "behavior-change".into()]),
            ["evidence `existing-work`"]
        );
        assert!(found_in_chain(&["retroactive".into()]).is_empty());
    }

    /// A saved name that leaves the ticket schema or the signal ids must get a `RENAMED` row,
    /// so that runs saved under it refuse instead of reading as normal runs. The fixture lists
    /// the names that runs save today.
    #[test]
    fn saved_names_change_only_with_a_renamed_row() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../adlc-next/tests/fixtures/saved_names.json"
        ))
        .unwrap();
        let schema: Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/schema/adlc.ticket-1.schema.json"
        ))
        .unwrap();
        let mut keys: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let ids: Vec<&str> = adlc_signals::SignalId::ALL
            .iter()
            .map(|id| id.as_str())
            .collect();
        for (saved, current, place) in [
            ("ticketKeys", &keys, Place::Key),
            ("signalIds", &ids, Place::SignalId),
        ] {
            let saved: Vec<&str> = fixture[saved]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap())
                .collect();
            for name in &saved {
                assert!(
                    current.contains(name)
                        || RENAMED.iter().any(|renamed| renamed.place == place
                            && renamed.old == *name
                            && current.contains(&renamed.new)),
                    "{name} is no longer read: add a RENAMED row for it, then update the fixture"
                );
            }
            for name in current {
                assert!(
                    saved.contains(name),
                    "{name} is new: add it to crates/adlc-next/tests/fixtures/saved_names.json"
                );
            }
        }
        for renamed in RENAMED {
            let current = match renamed.place {
                Place::Key => &keys,
                Place::SignalId => &ids,
            };
            assert!(!current.contains(&renamed.old), "{}", renamed.old);
        }
    }
}
