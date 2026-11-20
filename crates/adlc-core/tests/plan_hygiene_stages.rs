#[path = "support/planning_hygiene_vectors.rs"]
mod planning_hygiene_vectors;
mod support;

use serde_json::{Value, json};
use std::fs;
use support::model::{Call, Model};

fn answer(model: &mut Model, id: &str, text: &str) -> Value {
    model.one(Call::send_with(
        "answer",
        json!({"question":id,"text":text}),
    ))
}

fn questions() -> (Model, String) {
    let mut model = Model::builtin("plan-hygiene-questions");
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap().to_owned();
    support::planning::write_plan(&model.repo, &run);
    let dir = model.repo.join(format!(".adlc/changes/{run}"));
    fs::write(
        dir.join("questions.json"),
        r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."}]"#,
    )
    .unwrap();
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["step"], "questions", "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let reply = answer(&mut model, "D1", "CSV");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    let path = dir.join("ticket.json");
    let mut ticket: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ticket["decisions"][0]["noChange"] = json!(true);
    fs::write(path, ticket.to_string()).unwrap();
    (model, run)
}

#[test]
fn questions_done_refuses_extras_without_changing_the_plan_then_resumes() {
    let case = planning_hygiene_vectors::case("planning/stage-hygiene.jsonl", "questions-done");
    assert_eq!(case.str("source"), "untracked");
    let (mut model, run) = questions();
    let dir = model.repo.join(format!(".adlc/changes/{run}"));
    planning_hygiene_vectors::write_allowed(&case, &dir);
    let extra = dir.join(case.str("path"));
    fs::create_dir_all(extra.parent().unwrap()).unwrap();
    fs::write(&extra, "scratch").unwrap();
    let docs =
        ["ticket.json", "spec.md", "questions.json"].map(|name| fs::read(dir.join(name)).unwrap());
    let reply = model.one(Call::send_with("done", json!({"step":"questions"})));
    assert_eq!(reply["refusal"]["code"], "plan-extra-files", "{reply}");
    assert_eq!(
        reply["refusal"]["code"],
        case.get("expect")["code"],
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!(".adlc/changes/{run}/{}", case.str("path")))
    );
    assert_eq!(fs::read_to_string(&extra).unwrap(), "scratch");
    planning_hygiene_vectors::assert_allowed(&case, &dir);
    for (name, bytes) in ["ticket.json", "spec.md", "questions.json"]
        .iter()
        .zip(docs)
    {
        assert_eq!(fs::read(dir.join(name)).unwrap(), bytes);
    }
    fs::remove_file(&extra).unwrap();
    let reply = model.one(Call::send_with("done", json!({"step":"questions"})));
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["step"], case.get("expect")["retryStep"], "{reply}");
    planning_hygiene_vectors::assert_allowed(&case, &dir);
}

#[test]
fn revised_approval_done_checks_extras_before_probing_the_new_plan() {
    let case = planning_hygiene_vectors::case("planning/stage-hygiene.jsonl", "approval-done");
    assert_eq!(case.str("source"), "committed");
    let (mut model, run) = questions();
    let first = model.one(Call::send("done"));
    assert_eq!(first["step"], "plan-approval", "{first}");
    let first_id = first["questions"][0]["id"].as_str().unwrap().to_owned();
    let followup = answer(&mut model, &first_id, "change");
    let change_id = followup["questions"][0]["id"].as_str().unwrap().to_owned();
    let packet = answer(&mut model, &change_id, "Keep local caching out of scope.");
    assert_eq!(packet["dispatch"]["role"], "planner", "{packet}");

    let folder = format!(".adlc/changes/{run}");
    let dir = model.repo.join(&folder);
    fs::write(
        dir.join("spec.md"),
        support::planning::SPEC.replace("Remote storage.", "Local caching."),
    )
    .unwrap();
    planning_hygiene_vectors::write_allowed(&case, &dir);
    let extra = dir.join(case.str("path"));
    fs::create_dir_all(extra.parent().unwrap()).unwrap();
    fs::write(&extra, "scratch").unwrap();
    // Approval revisions keep the existing committed-plan ordering.
    support::planning::commit(&model.repo, &folder);
    let reply = model.one(Call::send_with("done", json!({"step":"plan-approval"})));
    assert_eq!(reply["refusal"]["code"], "plan-extra-files", "{reply}");
    assert_eq!(
        reply["refusal"]["code"],
        case.get("expect")["code"],
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!(".adlc/changes/{run}/{}", case.str("path")))
    );
    assert_eq!(fs::read_to_string(&extra).unwrap(), "scratch");
    planning_hygiene_vectors::assert_allowed(&case, &dir);

    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "plan-approval", "{status}");
    assert!(
        status["questions"]
            .as_array()
            .is_none_or(|questions| questions.iter().all(|q| q["id"]
                .as_str()
                .is_none_or(|id| !id.starts_with("approval-")))),
        "{status}"
    );
    fs::remove_file(&extra).unwrap();
    support::planning::commit(&model.repo, &folder);
    let revised = model.one(Call::send_with("done", json!({"step":"plan-approval"})));
    assert_eq!(revised["step"], "plan-approval", "{revised}");
    assert_eq!(
        revised["step"],
        case.get("expect")["retryStep"],
        "{revised}"
    );
    assert_eq!(revised["waitingFor"], "owner", "{revised}");
    assert_ne!(revised["questions"][0]["id"], first_id, "{revised}");
    planning_hygiene_vectors::assert_allowed(&case, &dir);
}
