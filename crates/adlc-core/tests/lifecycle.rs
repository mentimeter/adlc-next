//! A run from `start` to the end, driven by the scripted stand-in model
//! against `adlc-next serve`.

mod support;

use serde_json::{Value, json};
use support::model::{Call, Model, assert_packet, assert_refusal, note_path};

fn start(model: &mut Model) -> String {
    let reply = model.one(Call::send_with(
        "start",
        json!({ "request": "Keep line breaks" }),
    ));
    assert_packet(&reply, "stub-one", [1, 3]);
    reply["run"].as_str().expect("run id").to_string()
}

fn finish(model: &mut Model, run: &str, step: &str) -> Value {
    let mut replies = model.replay(vec![
        Call::write(note_path(run, step), "finished\n"),
        Call::send("done"),
    ]);
    replies.remove(0)
}

#[test]
fn start_then_three_stub_steps_in_order() {
    let mut model = Model::new("lifecycle-order");
    let run = start(&mut model);
    assert!(run.starts_with("T-"), "{run}");
    assert_packet(&model.one(Call::send("next")), "stub-one", [1, 3]);

    assert_packet(&finish(&mut model, &run, "stub-one"), "stub-two", [2, 3]);
    assert_packet(&finish(&mut model, &run, "stub-two"), "stub-three", [3, 3]);
    let last = finish(&mut model, &run, "stub-three");
    assert_eq!(last["ok"], true, "{last}");
    assert!(last["step"].is_null(), "{last}");
    assert_eq!(last["position"], json!([3, 3]));
    assert_eq!(last["waitingFor"], "owner");
    assert_eq!(last["mayWrite"], json!([]));
    assert_eq!(last["run"], run.as_str());

    let status = model.one(Call::send("status"));
    assert_eq!(status["finished"], true, "{status}");
}

#[test]
fn out_of_order_done_is_refused() {
    let mut model = Model::new("lifecycle-order-refused");
    start(&mut model);
    let reply = model.one(Call::send_with("done", json!({ "step": "stub-three" })));
    assert_refusal(&reply, "wrong-step");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("stub-one")
    );
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-one", "no step was skipped: {status}");
}

#[test]
fn done_before_start_is_refused_no_run() {
    let mut model = Model::new("lifecycle-no-run");
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "no-run");
    assert!(reply["refusal"]["next"].as_str().unwrap().contains("start"));
    let reply = model.one(Call::send("next"));
    assert_refusal(&reply, "no-run");
}

#[test]
fn start_with_an_open_run_is_refused() {
    let mut model = Model::new("lifecycle-run-open");
    let run = start(&mut model);
    let reply = model.one(Call::send_with("start", json!({ "request": "again" })));
    assert_refusal(&reply, "run-open");
    assert!(reply["refusal"]["next"].as_str().unwrap().contains(&run));
}

#[test]
fn done_before_write_is_not_ready_then_accepted() {
    let mut model = Model::new("lifecycle-not-ready");
    let run = start(&mut model);
    // One turn: `done` arrives before the write that makes it true.
    let replies = model.replay(vec![
        Call::send("done"),
        Call::write(note_path(&run, "stub-one"), "finished\n"),
        Call::send("done"),
    ]);
    assert_eq!(replies.len(), 2);
    assert_refusal(&replies[0], "not-ready");
    assert_packet(&replies[1], "stub-two", [2, 3]);
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-two", "{status}");
    assert_eq!(status["flail"]["count"], 0, "{status}");
}

#[test]
fn kill_mid_step_resumes_with_new_session() {
    let mut model = Model::new("lifecycle-kill");
    let run = start(&mut model);
    assert_packet(&finish(&mut model, &run, "stub-one"), "stub-two", [2, 3]);

    model.replay(vec![
        Call::Kill,
        Call::Restart {
            session: "s-2".into(),
        },
    ]);
    let resumed = model.one(Call::send("next"));
    assert_packet(&resumed, "stub-two", [2, 3]);
    assert_eq!(resumed["run"], run.as_str());
    let status = model.one(Call::send("status"));
    assert_eq!(status["session"], "s-2", "{status}");
    assert_eq!(status["step"], "stub-two", "{status}");

    let log = model.log(&run);
    let exchanges: Vec<&Value> = log.iter().filter(|e| e.get("request").is_some()).collect();
    // start, done, next, status (the restart sent nothing).
    assert_eq!(exchanges.len(), 4, "{log:?}");
    assert!(exchanges.iter().all(|e| e["reply"].is_object()));
    let adopted: Vec<&Value> = log
        .iter()
        .filter(|e| e["event"] == "session-adopted")
        .collect();
    assert_eq!(adopted.len(), 1, "{log:?}");
    assert_eq!(adopted[0]["from"], "s-1");
    assert_eq!(adopted[0]["to"], "s-2");
}

#[test]
fn flail_counter_hands_over_to_owner() {
    let mut model = Model::new("lifecycle-flail");
    start(&mut model);
    let first = model.one(Call::send("done"));
    assert_refusal(&first, "not-ready");
    let second = model.one(Call::send("done"));
    assert_refusal(&second, "not-ready");
    let third = model.one(Call::send("done"));
    assert_refusal(&third, "not-ready");
    let next_action = third["refusal"]["next"].as_str().unwrap();
    assert!(next_action.contains("owner"), "{next_action}");
    assert!(next_action.contains("handover-stub-one"), "{next_action}");

    let next = model.one(Call::send("next"));
    assert_eq!(next["waitingFor"], "owner", "{next}");
    assert_eq!(next["questions"][0]["id"], "handover-stub-one", "{next}");
    assert_eq!(next["questions"][0]["options"], json!(["retry", "stop"]));
    let status = model.one(Call::send("status"));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert_eq!(status["flail"], json!({ "count": 3, "limit": 3 }));
    assert!(status["handover"].is_string(), "{status}");

    assert_refusal(&model.one(Call::send("done")), "waiting-for-owner");
}

#[test]
fn every_request_and_answer_is_logged() {
    let mut model = Model::new("lifecycle-log");
    let run = start(&mut model);
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    let answer = model.one(Call::send_with(
        "answer",
        json!({ "question": "handover-stub-one", "text": "retry" }),
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    let odd = model.one(Call::send_with(
        "answer",
        json!({ "question": "no-such-question", "text": "  Exactly   this  " }),
    ));
    assert_refusal(&odd, "unknown-question");

    let log = model.log(&run);
    let exchanges: Vec<&Value> = log.iter().filter(|e| e.get("request").is_some()).collect();
    assert_eq!(exchanges.len(), 6, "start, 3 done, 2 answers: {log:?}");
    assert_eq!(exchanges[0]["request"]["op"], "start");
    assert_eq!(exchanges[4]["request"]["text"], "retry");
    assert_eq!(exchanges[4]["reply"]["ok"], true);
    assert_eq!(exchanges[5]["request"]["text"], "  Exactly   this  ");
    assert_eq!(exchanges[5]["reply"]["refusal"]["code"], "unknown-question");
    assert!(exchanges.iter().all(|e| e["ts"].is_number()));
}
