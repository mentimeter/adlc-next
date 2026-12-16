//! A stand-in for the harness subagents of the review roles in scenario tests.
//!
//! Review roles take only the harness route: the core writes a packet, and a subagent writes
//! the answer file. The stand-in reads each answer from the gateway stub of the test, in
//! dispatch order, so a test scripts reviewer, second-opinion, dismissal and eval answers as
//! stub replies. The premortem subagent raises no item and uses no stub reply.

use adlc_models::{ApiKey, GatewayProvider, ModelId, ModelRequest, Provider};
use serde_json::{Value, json};
use std::path::Path;

/// Marks the run's harness as one with subagents, as the Claude Code and OpenCode adapters
/// report. Second-opinion and the dismissal check need them.
pub fn report_subagents(state_dir: &Path) {
    let path = state_dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["capabilities"]["subagents"] = json!(true);
    std::fs::write(path, state.to_string()).unwrap();
}

/// Writes and commits the answer files that `reply` asks review subagents for, each from the
/// next reply of the gateway stub at `gateway`. A premortem dispatch gets an answer with no
/// item. Returns whether it wrote a file.
pub fn answer(top: &Path, reply: &Value, gateway: &str) -> bool {
    if reply["dispatch"]["role"] == "premortem" {
        return answer_premortem(top, reply);
    }
    let reviewer = reply["dispatch"]["role"]
        .as_str()
        .is_some_and(|role| role.starts_with("reviewer."));
    let Some(paths) = reply["mayWrite"].as_array().filter(|_| reviewer) else {
        return false;
    };
    let provider = GatewayProvider::new(
        ApiKey::new(["synthetic", "key"].join("-")).unwrap(),
        gateway,
    )
    .unwrap();
    let mut wrote = false;
    for path in paths.iter().filter_map(Value::as_str) {
        let file = top.join(path);
        if file.exists() {
            continue;
        }
        let answer = provider
            .send(&ModelRequest {
                model: ModelId::parse("synthetic/reviewer").unwrap(),
                effort: None,
                system: String::new(),
                packet: path.into(),
                schema: json!({}),
                timeout: std::time::Duration::from_secs(30),
            })
            .unwrap_or_else(|error| panic!("no stub answer for {path}: {error:?}"))
            .answer;
        let mut answer = answer;
        if answer.get("findings").is_some() {
            answer["complete"] = json!(true);
        }
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, answer.to_string()).unwrap();
        wrote = true;
    }
    if wrote {
        commit(top, "Synthetic review answers");
    }
    wrote
}

/// Writes and commits an answer with no item to each premortem file that `reply` names.
fn answer_premortem(top: &Path, reply: &Value) -> bool {
    let mut wrote = false;
    for path in reply["mayWrite"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let file = top.join(path);
        if file.exists() {
            continue;
        }
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, json!({"items": []}).to_string()).unwrap();
        wrote = true;
    }
    if wrote {
        commit(top, "Premortem");
    }
    wrote
}

fn commit(top: &Path, message: &str) {
    super::git(top, &["add", "--", ".adlc"]);
    super::git(top, &["commit", "--quiet", "--no-gpg-sign", "-m", message]);
}
