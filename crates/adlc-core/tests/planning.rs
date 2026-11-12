mod support;
use serde_json::{Value, json};
use support::model::{Call, Model, assert_packet, assert_refusal};

const SPEC: &str = include_str!("../../adlc-ticket/tests/fixtures/specs/good.md");
const TICKET: &str = include_str!("../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

fn start(label: &str) -> (Model, String) {
    let mut model = Model::builtin(label);
    let reply = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows as text"}),
    ));
    let run = reply["run"].as_str().unwrap().to_owned();
    (model, run)
}
fn write(model: &mut Model, run: &str, file: &str, text: &str) {
    model.replay(vec![Call::write(
        format!(".adlc/changes/{run}/{file}"),
        text,
    )]);
}
fn ticket(model: &Model, run: &str) -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(model.repo.join(format!(".adlc/changes/{run}/ticket.json")))
            .unwrap(),
    )
    .unwrap()
}
fn save_ticket(model: &mut Model, run: &str, value: &Value) {
    write(model, run, "ticket.json", &value.to_string());
}
fn valid_files(model: &mut Model, run: &str) {
    let mut value: Value = serde_json::from_str(TICKET).unwrap();
    value["id"] = json!(run);
    value["decisions"] = json!([]);
    save_ticket(model, run, &value);
    write(model, run, "spec.md", SPEC);
}
fn questions(model: &mut Model, run: &str) {
    valid_files(model, run);
    write(
        model,
        run,
        "questions.json",
        r#"[{"id":"D1","text":"Which format?","options":[]}]"#,
    );
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["step"], "questions", "{reply}");
    assert_eq!(reply["questions"][0]["id"], "D1");
    assert_eq!(reply["waitingFor"], "owner");
}
fn answer(model: &mut Model, id: &str, text: &str) -> Value {
    model.one(Call::send_with(
        "answer",
        json!({"question":id,"text":text}),
    ))
}
fn approval(model: &mut Model, run: &str) -> Value {
    questions(model, run);
    answer(model, "D1", "CSV");
    let mut value = ticket(model, run);
    value["decisions"][0]["noChange"] = json!(true);
    save_ticket(model, run, &value);
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    reply
}
fn approve(model: &mut Model, reply: &Value) {
    answer(
        model,
        reply["questions"][0]["id"].as_str().unwrap(),
        "approve",
    );
}

#[test]
fn start_dispatches_the_planner() {
    let (mut model, run) = start("planning-dispatch");
    let reply = model.one(Call::send("next"));
    assert_packet(&reply, "plan", [1, 3]);
    assert_eq!(reply["dispatch"]["role"], "planner");
    assert!(reply["dispatch"]["model"].is_null());
    assert!(reply["dispatch"]["effort"].is_null());
    let brief = reply["dispatch"]["brief"].as_str().unwrap();
    assert!(brief.contains(&run) && brief.contains("Export rows as text"));
    assert!(brief.split_whitespace().count() <= 300);
}
#[test]
fn plan_refuses_bad_ticket_then_accepts() {
    let (mut model, run) = start("planning-ticket");
    valid_files(&mut model, &run);
    let mut value = ticket(&model, &run);
    value["id"] = json!(run.to_lowercase());
    save_ticket(&mut model, &run, &value);
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("/id")
    );
    value["id"] = json!(run);
    save_ticket(&mut model, &run, &value);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
}
#[test]
fn plan_refuses_done_when_without_check() {
    let (mut model, run) = start("planning-check");
    valid_files(&mut model, &run);
    write(
        &mut model,
        &run,
        "spec.md",
        &SPEC.replace("Check 2: `cargo test`", ""),
    );
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Empty input works.")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Check 2:")
    );
}
#[test]
fn answer_without_spec_change_or_no_change_keeps_planning_open() {
    let (mut model, run) = start("planning-answer");
    questions(&mut model, &run);
    assert_eq!(
        answer(&mut model, "D1", "  Use CSV, not JSON  ")["ok"],
        true
    );
    let mut value = ticket(&model, &run);
    assert_eq!(value["decisions"][0]["answer"], "  Use CSV, not JSON  ");
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    assert!(reply["refusal"]["message"].as_str().unwrap().contains("D1"));
    assert_eq!(model.one(Call::send("status"))["step"], "questions");
    value["decisions"][0]["noChange"] = json!(true);
    save_ticket(&mut model, &run, &value);
    assert_eq!(model.one(Call::send("done"))["step"], "plan-approval");
}
#[test]
fn spec_section_unchanged_is_refused() {
    let (mut model, run) = start("planning-unchanged");
    questions(&mut model, &run);
    answer(&mut model, "D1", "CSV");
    let mut value = ticket(&model, &run);
    value["decisions"][0]["specSection"] = json!("Behavior");
    save_ticket(&mut model, &run, &value);
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    assert!(reply["refusal"]["message"].as_str().unwrap().contains("D1"));
    write(
        &mut model,
        &run,
        "spec.md",
        &SPEC.replace("Use plain text.", "Use CSV."),
    );
    assert_eq!(model.one(Call::send("done"))["step"], "plan-approval");
}
#[test]
fn edited_answer_in_ticket_is_refused() {
    let (mut model, run) = start("planning-edited-answer");
    questions(&mut model, &run);
    answer(&mut model, "D1", "CSV");
    let mut value = ticket(&model, &run);
    value["decisions"][0]["answer"] = json!("TSV");
    value["decisions"][0]["noChange"] = json!(true);
    save_ticket(&mut model, &run, &value);
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    assert!(reply["refusal"]["message"].as_str().unwrap().contains("D1"));
}
#[test]
fn behavior_edit_keeps_the_approval() {
    let (mut model, run) = start("planning-behavior");
    let reply = approval(&mut model, &run);
    approve(&mut model, &reply);
    write(
        &mut model,
        &run,
        "spec.md",
        &SPEC.replace("Use plain text.", "Use CSV."),
    );
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["questions"].is_null());
    assert_eq!(model.one(Call::send("status"))["finished"], true);
}
#[test]
fn done_when_edit_voids_approval_and_shows_only_its_diff() {
    let (mut model, run) = start("planning-approval-diff");
    let reply = approval(&mut model, &run);
    let old = reply["questions"][0]["id"].clone();
    approve(&mut model, &reply);
    write(
        &mut model,
        &run,
        "spec.md",
        &SPEC.replace("Rows are exported.", "Rows are saved."),
    );
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["waitingFor"], "owner");
    let qs = reply["questions"].as_array().unwrap();
    assert_eq!(qs.len(), 1);
    assert_ne!(qs[0]["id"], old);
    assert!(qs[0]["id"].as_str().unwrap().starts_with("approval-"));
    let text = qs[0]["text"].as_str().unwrap();
    for included in ["## Done when", "- Rows are exported.", "+ Rows are saved."] {
        assert!(text.contains(included), "{text}");
    }
    for excluded in [
        "Remote storage.",
        "Keep exported rows readable.",
        "Use plain text.",
        "CSV",
    ] {
        assert!(!text.contains(excluded), "{text}");
    }
    approve(&mut model, &reply);
    assert!(model.one(Call::send("done"))["step"].is_null());
    assert_eq!(model.one(Call::send("status"))["finished"], true);
}
#[test]
fn change_answer_keeps_approval_open() {
    let (mut model, run) = start("planning-change");
    let reply = approval(&mut model, &run);
    answer(
        &mut model,
        reply["questions"][0]["id"].as_str().unwrap(),
        "change",
    );
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    assert_eq!(model.one(Call::send("status"))["step"], "plan-approval");
    write(
        &mut model,
        &run,
        "spec.md",
        &SPEC.replace("Rows are exported.", "Rows are saved."),
    );
    assert_eq!(model.one(Call::send("done"))["waitingFor"], "owner");
}
