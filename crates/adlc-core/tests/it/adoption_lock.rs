use crate::support;

use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use support::model::{Call, Model, assert_refusal};

const PROMPT: Duration = Duration::from_secs(3);
const FINISH: Duration = Duration::from_secs(40);

fn state(model: &Model, run: &str) -> Value {
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn conflicting_start_returns_while_run_locked_and_blocks_resume_after_restart() {
    let mut model = Model::new("adoption-lock-conflict").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let title = started["sessionTitle"].as_str().unwrap().to_owned();
    let before = state(&model, &run);
    assert_eq!(before["session"], "s-1");
    assert_eq!(before["root_session"], "s-1");

    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let lock = adlc_core::state::lock(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let reply = model.one(Call::send_with(
            "start",
            json!({"session":"s-2","request":"Fix a chart"}),
        ));
        let _ = tx.send((model, reply));
    });
    let early = rx.recv_timeout(PROMPT);
    drop(lock);
    let (mut model, refusal, was_prompt) = match early {
        Ok((model, refusal)) => (model, refusal, true),
        Err(_) => {
            let (model, refusal) = rx
                .recv_timeout(FINISH)
                .expect("start did not finish after unlocking");
            (model, refusal, false)
        }
    };
    worker.join().unwrap();

    assert_refusal(&refusal, "run-open");
    model.replay(vec![Call::Restart {
        session: "s-2".into(),
    }]);
    let next = model.one(Call::send("next"));
    let after = state(&model, &run);
    let holder = model.one(Call::send_with("status", json!({"session":"s-1"})));
    assert_refusal(&next, "resume-confirmation-required");
    assert!(next.get("sessionTitle").is_none(), "{next}");
    assert_eq!(after["session"], before["session"]);
    assert_eq!(after["root_session"], before["root_session"]);
    assert_eq!(after["open"], before["open"]);
    assert_eq!(holder["sessionTitle"], title, "{holder}");
    assert!(
        was_prompt,
        "conflicting start waited for the run lock: {refusal}"
    );
}

#[test]
fn another_run_still_guards_a_session_blocked_from_the_first_run() {
    let mut model = Model::new("adoption-lock-other-guard").with_personal_settings();
    let other = adlc_conformance::target_scratch!("adoption-lock-second");
    let other_dir = other.path.clone();
    let worktree = adlc_conformance::test_env::git()
        .current_dir(&model.repo)
        .args(["worktree", "add", "--quiet", "-b", "second"])
        .arg(&other_dir)
        .output()
        .unwrap();
    assert!(
        worktree.status.success(),
        "{}",
        String::from_utf8_lossy(&worktree.stderr)
    );
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    assert_eq!(started["ok"], true, "{started}");
    let blocked = model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    assert_refusal(&blocked, "run-open");
    let settings = model.repo.join(".git/personal/settings.json");
    let mut other = Serve::start_with_env(
        Path::new(support::BIN),
        &other_dir,
        &[
            ("ADLC_NEXT_STEP_TABLE", "stubs"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let started_other = other
        .ask(
            &json!({"id":"start","op":"start","session":"s-2","request":"Fix a chart"}).to_string(),
            FINISH,
        )
        .unwrap();
    assert_eq!(started_other["ok"], true, "{started_other}");
    let guard = other.ask(
        &json!({"id":"guard","op":"tool-before","session":"s-2","tool":"write","args":{"filePath":"src/new.txt","content":"note"}}).to_string(),
        FINISH,
    ).unwrap();
    assert_eq!(guard["decision"], "deny", "{guard}");
}

#[test]
fn unrelated_run_holder_continues_while_blocked_run_is_locked() {
    let mut model = Model::new("adoption-lock-unrelated").with_personal_settings();
    let other = adlc_conformance::target_scratch!("adoption-lock-other");
    let other_dir = other.path.clone();
    let worktree = adlc_conformance::test_env::git()
        .current_dir(&model.repo)
        .args(["worktree", "add", "--quiet", "-b", "other"])
        .arg(&other_dir)
        .output()
        .unwrap();
    assert!(
        worktree.status.success(),
        "{}",
        String::from_utf8_lossy(&worktree.stderr)
    );

    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let refused = model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    assert_refusal(&refused, "run-open");

    let settings = model.repo.join(".git/personal/settings.json");
    let mut other = Serve::start_with_env(
        Path::new(support::BIN),
        &other_dir,
        &[
            ("ADLC_NEXT_STEP_TABLE", "stubs"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let started_other = other
        .ask(
            &json!({"id":"other-start","op":"start","session":"s-3","request":"Add a table"})
                .to_string(),
            FINISH,
        )
        .unwrap();
    assert_eq!(started_other["ok"], true, "{started_other}");
    let other_run = started_other["run"].as_str().unwrap().to_owned();
    assert_ne!(other_run, run);

    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let lock = adlc_core::state::lock(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let reply = other.ask(
            &json!({"id":"other-next","op":"next","session":"s-3"}).to_string(),
            FINISH,
        );
        let _ = tx.send(reply);
    });
    let early = rx.recv_timeout(PROMPT);
    drop(lock);
    let (reply, was_prompt) = match early {
        Ok(reply) => (reply, true),
        Err(_) => (
            rx.recv_timeout(FINISH)
                .expect("next did not finish after unlocking"),
            false,
        ),
    };
    worker.join().unwrap();
    let reply = reply.unwrap();
    assert!(
        was_prompt,
        "unrelated holder waited for the other run lock: {reply}"
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["run"], other_run, "{reply}");
}
