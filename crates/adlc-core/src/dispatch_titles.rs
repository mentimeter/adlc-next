//! The titles that the core gave the latest dispatches of a session, so `tool-before` can
//! put the core's title in a subagent call even when the agent wrote another description.

use crate::state;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Entry {
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    brief: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Record {
    dispatches: Vec<Entry>,
}

fn file(common_dir: &Path, session: &str) -> Option<PathBuf> {
    state::valid_session_id(session)
        .then(|| state::session_file(common_dir, session).with_extension("dispatches"))
}

fn write(common_dir: &Path, session: &str, entries: Vec<Entry>) -> io::Result<()> {
    let Some(path) = file(common_dir, session) else {
        return Ok(());
    };
    if read(&path).as_ref() == Some(&entries) {
        return Ok(());
    }
    std::fs::create_dir_all(state::sessions_dir(common_dir))?;
    let bytes = serde_json::to_vec(&Record {
        dispatches: entries,
    })
    .map_err(io::Error::other)?;
    adlc_evidence::write_atomic(&path, &bytes)
}

fn clear(common_dir: &Path, session: &str) -> io::Result<()> {
    let Some(path) = file(common_dir, session) else {
        return Ok(());
    };
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn read(path: &Path) -> Option<Vec<Entry>> {
    Some(
        serde_json::from_slice::<Record>(&std::fs::read(path).ok()?)
            .ok()?
            .dispatches,
    )
}

fn push_dispatch(dispatch: &Value, entries: &mut Vec<Entry>) {
    let Some(title) = dispatch
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
    else {
        return;
    };
    let entry = Entry {
        title: title.to_owned(),
        brief: dispatch
            .get("brief")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    if !entries.contains(&entry) {
        entries.push(entry);
    }
}

fn extract(reply: &Value) -> Vec<Entry> {
    let mut entries = Vec::new();
    if let Some(dispatch) = reply.get("dispatch") {
        push_dispatch(dispatch, &mut entries);
    }
    if let Some(dispatches) = reply.get("dispatches").and_then(Value::as_array) {
        for dispatch in dispatches {
            push_dispatch(dispatch, &mut entries);
        }
    }
    if let Some(dispatch) = reply.pointer("/refusal/dispatch") {
        push_dispatch(dispatch, &mut entries);
    }
    if let Some(questions) = reply.get("questions").and_then(Value::as_array) {
        for question in questions {
            let entry = Entry {
                title: question
                    .pointer("/dispatch/title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                brief: question
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            if !entry.title.trim().is_empty() && !entries.contains(&entry) {
                entries.push(entry);
            }
        }
    }
    entries
}

fn clears(reply: &Value) -> bool {
    reply.get("instruction").is_some_and(Value::is_string)
        || reply.get("waitingFor").and_then(Value::as_str) == Some("subagent")
        || reply.get("finished").and_then(Value::as_bool) == Some(true)
}

/// Saves the dispatch titles of `reply` for `session`, or clears the earlier titles when the
/// reply is a packet that offers no dispatch, a wait for a subagent or the end of the run.
pub(crate) fn record_reply(common_dir: &Path, session: &str, reply: &Value) -> io::Result<()> {
    let entries = extract(reply);
    if !entries.is_empty() {
        return write(common_dir, session, entries);
    }
    if clears(reply) {
        return clear(common_dir, session);
    }
    Ok(())
}

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn title_from_entries(entries: &[Entry], prompt: &str) -> Option<String> {
    let prompt = normalize(prompt);
    let mut best: Option<(&str, usize)> = None;
    for entry in entries {
        let Some(brief) = entry.brief.as_deref().map(normalize) else {
            continue;
        };
        if brief.is_empty() || !prompt.contains(&brief) {
            continue;
        }
        if best.is_none_or(|(_, len)| brief.len() > len) {
            best = Some((entry.title.as_str(), brief.len()));
        }
    }
    if let Some((title, _)) = best {
        return Some(title.to_owned());
    }
    (entries.len() == 1).then(|| entries[0].title.clone())
}

/// The core's title for the subagent call that `args` describes, when the latest reply of
/// `session` offered a dispatch that the call matches.
pub(crate) fn title_for(
    common_dir: &Path,
    session: &str,
    tool: &str,
    args: &Value,
) -> Option<String> {
    if !matches!(tool, "task" | "subagent") {
        return None;
    }
    let args = args.as_object()?;
    if args.get("sessionID").is_some_and(Value::is_string) {
        return None;
    }
    let prompt = args
        .get("prompt")
        .or_else(|| args.get("brief"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let path = file(common_dir, session)?;
    let entries = read(&path)?;
    if entries.is_empty() {
        return None;
    }
    title_from_entries(&entries, prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_takes_the_title_of_the_dispatch_whose_brief_it_carries() {
        let entries = vec![
            Entry {
                title: "P5 Review · Correctness".into(),
                brief: Some("Review correctness.".into()),
            },
            Entry {
                title: "P5 Review · Security".into(),
                brief: Some("Review security.".into()),
            },
        ];
        for (prompt, expected) in [
            (
                "Working directory: /repo\n\nReview correctness.",
                Some("P5 Review · Correctness"),
            ),
            (
                "Review security.\nExtra words.",
                Some("P5 Review · Security"),
            ),
            ("Review both.", None),
        ] {
            assert_eq!(
                title_from_entries(&entries, prompt).as_deref(),
                expected,
                "{prompt}"
            );
        }
        let single = [Entry {
            title: "P1 Plan · Write plan".into(),
            brief: Some("Write the plan.".into()),
        }];
        assert_eq!(
            title_from_entries(&single, "An invented prompt.").as_deref(),
            Some("P1 Plan · Write plan")
        );
    }

    #[test]
    fn replies_record_packet_refusal_and_question_titles_and_clear_when_none_remain() {
        let scratch = adlc_conformance::fixture::Scratch::temp("dispatch-titles");
        let common = scratch.join(".git");
        let session = "session-one";
        let packet = json!({
            "ok": true,
            "instruction": "Dispatch.",
            "dispatch": {"title": "P1 Plan · Write plan", "brief": "Write the plan."},
        });
        record_reply(&common, session, &packet).unwrap();
        assert_eq!(
            title_for(
                &common,
                session,
                "subagent",
                &json!({"description": "mine", "prompt": "Write the plan."}),
            )
            .as_deref(),
            Some("P1 Plan · Write plan")
        );
        let refusal = json!({
            "ok": false,
            "refusal": {
                "code": "judge-dispatch",
                "dispatch": {"title": "P4 Build · Triage diff", "brief": "Read the judge packet."},
            },
        });
        record_reply(&common, session, &refusal).unwrap();
        assert_eq!(
            title_for(
                &common,
                session,
                "task",
                &json!({"description": "mine", "prompt": "Read the judge packet."}),
            )
            .as_deref(),
            Some("P4 Build · Triage diff")
        );
        let question = json!({
            "ok": true,
            "instruction": "Relay.",
            "questions": [{"id": "D1", "text": "Which runner?", "dispatch": {"title": "P1 Plan · Ask: which runner?"}}],
        });
        record_reply(&common, session, &question).unwrap();
        assert_eq!(
            title_for(
                &common,
                session,
                "subagent",
                &json!({"description": "mine", "prompt": "Ask: Which runner?"}),
            )
            .as_deref(),
            Some("P1 Plan · Ask: which runner?")
        );
        record_reply(
            &common,
            session,
            &json!({"ok": true, "instruction": "Call done.", "dispatch": null}),
        )
        .unwrap();
        assert_eq!(
            title_for(
                &common,
                session,
                "subagent",
                &json!({"prompt": "Anything."})
            ),
            None
        );
    }
}
