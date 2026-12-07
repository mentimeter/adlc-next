//! Contract §7.2, "Remote run actions": a chat that does not hold a run stops it,
//! retries it or answers its planner question, only through the core's page.
use crate::support;

use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio};
use support::model::{Call, Model};

const ANSWER: &str = "Yes, send this answer";
const RETRY: &str = "Yes, retry this step";
const STOP: &str = "Yes, stop this run";

fn chat_in(dir: &Path, repo: &Path, request: Value) -> Value {
    let mut child = support::command()
        .current_dir(dir)
        .env(
            "ADLC_NEXT_SETTINGS",
            repo.join(".git/personal/settings.json"),
        )
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

fn click(model: &Model, session: &str, prompt: &Value, button: &str) -> Value {
    chat_in(
        &model.repo,
        &model.repo,
        json!({"session":session,"tool":"openchamber_render","input":prompt["confirmPage"],
            "data":{"button":button},"nonces":[prompt["forward"]]}),
    )
}

fn state_path(repo: &Path, run: &str) -> std::path::PathBuf {
    repo.join(format!(".git/adlc-next/runs/{run}/state.json"))
}

fn state(repo: &Path, run: &str) -> Value {
    serde_json::from_slice(&std::fs::read(state_path(repo, run)).unwrap()).unwrap()
}

fn edit_state(repo: &Path, run: &str, edit: impl FnOnce(&mut Value)) {
    let mut value = state(repo, run);
    edit(&mut value);
    std::fs::write(state_path(repo, run), value.to_string()).unwrap();
}

fn ask_question(repo: &Path, run: &str, id: &str, options: &[&str]) {
    edit_state(repo, run, |st| {
        st["questions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"text":format!("Question {id}?"),"options":options}));
        st["waiting_for"] = json!("owner");
    });
}

fn root(model: &mut Model, session: &str) {
    let reply = model.one(Call::send_with(
        "tool-before",
        json!({"session":session,"parentSession":null,"tool":"read","args":{"path":"README.md"}}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
}

/// A run held by `holder`, and a recorded top-level chat `remote` that does not hold it.
fn setup(label: &str) -> (Model, String) {
    let mut model = Model::new(label).with_personal_settings();
    let started = model.one(Call::send_with(
        "start",
        json!({"session":"holder","request":"Add a note"}),
    ));
    let run = started["run"].as_str().unwrap().to_owned();
    root(&mut model, "remote");
    (model, run)
}

fn request(model: &mut Model, session: &str, params: Value) -> Value {
    model.one(Call::send_with(
        "confirm",
        json!({"session":session,"kind":"remote-run","params":params,"reason":"From the run list"}),
    ))
}

fn remote_entries(model: &Model, run: &str) -> Vec<Value> {
    model
        .log(run)
        .into_iter()
        .filter(|entry| entry["request"]["source"] == "remote-page")
        .collect()
}

#[test]
fn remote_answer_records_the_owner_answer_without_moving_the_run() {
    let (mut model, run) = setup("remote-answer");
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    edit_state(&model.repo, &run, |st| {
        st["namedIssue"] = json!({"ref":"#7","url":"https://example.invalid/issues/7","read":true});
        st["questions"][0]["text"] = json!("Use <b>bold</b> & \"quotes\"?");
    });
    let prompt = request(
        &mut model,
        "remote",
        json!({"run":run,"action":"answer","question":"D1","answer":"2"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    for shown in [
        run.as_str(),
        "Issue: #7",
        "Question D1: Use &lt;b&gt;bold&lt;/b&gt; &amp; &quot;quotes&quot;?",
        "Options: Markdown | Plain text",
        "Answer: Plain text",
        "Holder chat: holder",
        "Worktree: ",
    ] {
        assert!(html.contains(shown), "{shown}: {html}");
    }
    assert!(
        prompt["instruction"]
            .as_str()
            .is_some_and(|text| text.contains("Show confirmPage unchanged")),
        "{prompt}"
    );
    let reply = click(&model, "remote", &prompt, ANSWER);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["answer"], "Plain text", "{reply}");
    assert_eq!(reply["holder"]["session"], "holder", "{reply}");
    assert!(
        reply["text"]
            .as_str()
            .is_some_and(|text| text.contains("send any message in that chat")),
        "{reply}"
    );
    assert!(reply.get("packet").is_none() && reply.get("step").is_none());
    let saved = state(&model.repo, &run);
    assert_eq!(saved["session"], "holder", "the run must not move: {saved}");
    assert!(saved["questions"].as_array().unwrap().is_empty(), "{saved}");
    let answer = saved["answers"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(answer["question"], "D1");
    assert_eq!(answer["text"], "Plain text");
    assert!(answer.get("by").is_none_or(|by| by == "owner"), "{answer}");
    let entries = remote_entries(&model, &run);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(!html.contains("<b>bold"), "{html}");
    assert_eq!(entries[0]["request"]["op"], "answer");
    assert_eq!(entries[0]["request"]["session"], "remote");
    assert_eq!(entries[0]["request"]["holder"], "holder");
    // The holder continues the run in its own chat.
    let next = model.one(Call::send_with("next", json!({"session":"holder"})));
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(state(&model.repo, &run)["session"], "holder");
    // The page acts once.
    let replay = click(&model, "remote", &prompt, ANSWER);
    assert_eq!(replay["refusal"]["code"], "confirmation-stale", "{replay}");
    assert_eq!(remote_entries(&model, &run).len(), 1);
}

#[test]
fn remote_retry_answers_the_offered_handover() {
    let (mut model, run) = setup("remote-retry");
    ask_question(&model.repo, &run, "handover-stub-one", &["retry", "stop"]);
    let prompt = request(&mut model, "remote", json!({"run":run,"action":"retry"}));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let reply = click(&model, "remote", &prompt, RETRY);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["action"], "retry", "{reply}");
    let saved = state(&model.repo, &run);
    assert_eq!(saved["status"], "open");
    assert_eq!(saved["session"], "holder");
    let answer = saved["answers"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(answer["question"], "handover-stub-one");
    assert_eq!(answer["text"], "retry");
}

#[test]
fn remote_stop_stops_the_run_and_keeps_the_holder() {
    let (mut model, run) = setup("remote-stop");
    let prompt = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(
        html.contains("does not end an agent that is already running"),
        "{html}"
    );
    let reply = click(&model, "remote", &prompt, STOP);
    assert_eq!(reply["ok"], true, "{reply}");
    let saved = state(&model.repo, &run);
    assert_eq!(saved["status"], "stopped");
    assert_eq!(saved["session"], "holder");
    let entries = remote_entries(&model, &run);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["request"]["op"], "stop");
    assert_eq!(entries[0]["request"]["session"], "remote");
    assert_eq!(entries[0]["request"]["holder"], "holder");
}

#[test]
fn only_the_page_click_of_the_requesting_top_level_chat_acts() {
    let (mut model, run) = setup("remote-proof");
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    let params = json!({"run":run,"action":"answer","question":"D1","answer":"Markdown"});
    // A relayed go-ahead is not a click.
    let relayed = model.one(Call::send_with(
        "confirm",
        json!({"session":"remote","kind":"remote-run","params":params,"reply":"yes, do it"}),
    ));
    assert_eq!(relayed["refusal"]["code"], "confirmation-kind", "{relayed}");
    // A child chat or a chat of unknown ancestry cannot request one.
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"remote","tool":"read","args":{"path":"README.md"}}),
    ));
    for session in ["child", "never-reported"] {
        let refused = request(&mut model, session, params.clone());
        assert_eq!(
            refused["refusal"]["code"], "confirmation-session",
            "{session}: {refused}"
        );
    }
    // An agent-provided flag is not a field.
    let mut flagged = params.clone();
    flagged["confirmed"] = json!(true);
    assert_eq!(
        request(&mut model, "remote", flagged)["refusal"]["code"],
        "bad-request"
    );
    let prompt = request(&mut model, "remote", params);
    assert_eq!(prompt["ok"], true, "{prompt}");
    // The question form proves nothing.
    let form = chat_in(
        &model.repo,
        &model.repo,
        json!({"session":"remote","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[[ANSWER]],"nonces":[prompt["forward"]]}),
    );
    assert!(
        form["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was confirmed")),
        "{form}"
    );
    // A page without the forwarded nonce proves nothing.
    let forged = chat_in(
        &model.repo,
        &model.repo,
        json!({"session":"remote","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":ANSWER}}),
    );
    assert!(
        forged["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was signed or confirmed")
    );
    // The holder, an ancestor or another chat cannot click this chat's page.
    root(&mut model, "other");
    for session in ["holder", "other", "child"] {
        let reply = click(&model, session, &prompt, ANSWER);
        assert_eq!(reply["ok"], false, "{session}: {reply}");
    }
    let saved = state(&model.repo, &run);
    assert!(saved["answers"].as_array().unwrap().is_empty(), "{saved}");
    assert!(remote_entries(&model, &run).is_empty());
}

#[test]
fn unsupported_questions_and_answers_refuse_before_a_page() {
    let (mut model, run) = setup("remote-unsupported");
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    ask_question(&model.repo, &run, "approval-0123456789ab", &["approve"]);
    ask_question(&model.repo, &run, "handover-stub-one", &["stop"]);
    ask_question(&model.repo, &run, "D3", &["1 file", "2 files"]);
    for (params, code) in [
        (
            json!({"run":run,"action":"answer","question":"approval-0123456789ab","answer":"approve"}),
            "remote-question-unsupported",
        ),
        (
            json!({"run":run,"action":"answer","question":"handover-stub-one","answer":"stop"}),
            "remote-question-unsupported",
        ),
        (
            json!({"run":run,"action":"retry"}),
            "remote-question-unsupported",
        ),
        (
            json!({"run":run,"action":"answer","question":"D9","answer":"x"}),
            "unknown-question",
        ),
        (
            json!({"run":run,"action":"answer","question":"D3","answer":"2"}),
            "unclear-answer",
        ),
        (
            json!({"run":run,"action":"stop","question":"D1"}),
            "bad-request",
        ),
        (json!({"action":"stop"}), "bad-request"),
        (
            json!({"run":run,"action":"stop","commonDir":"/elsewhere"}),
            "remote-repository",
        ),
    ] {
        let reply = request(&mut model, "remote", params.clone());
        assert_eq!(reply["refusal"]["code"], code, "{params}: {reply}");
    }
}

#[test]
fn stale_pages_refuse_and_change_nothing() {
    let (mut model, run) = setup("remote-stale");
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    let params = json!({"run":run,"action":"answer","question":"D1","answer":"Markdown"});
    // The question text changed after the page was shown.
    let prompt = request(&mut model, "remote", params.clone());
    edit_state(&model.repo, &run, |st| {
        st["questions"][0]["text"] = json!("A different question?");
    });
    let reply = click(&model, "remote", &prompt, ANSWER);
    assert_eq!(reply["refusal"]["code"], "confirmation-stale", "{reply}");
    // The holder answered first, in a simultaneous action.
    edit_state(&model.repo, &run, |st| {
        st["questions"][0]["text"] = json!("Question D1?");
    });
    let first = request(&mut model, "remote", params.clone());
    root(&mut model, "second");
    let second = request(&mut model, "second", params.clone());
    assert_eq!(click(&model, "second", &second, ANSWER)["ok"], true);
    let late = click(&model, "remote", &first, ANSWER);
    assert_eq!(late["refusal"]["code"], "confirmation-stale", "{late}");
    let saved = state(&model.repo, &run);
    assert_eq!(saved["answers"].as_array().unwrap().len(), 1, "{saved}");
    // A cancelled page does nothing.
    ask_question(&model.repo, &run, "D2", &["One", "Two"]);
    let prompt = request(
        &mut model,
        "remote",
        json!({"run":run,"action":"answer","question":"D2","answer":"One"}),
    );
    let cancelled = click(&model, "remote", &prompt, "Do not answer");
    assert_eq!(
        cancelled["refusal"]["code"], "confirmation-cancelled",
        "{cancelled}"
    );
    // A newer request replaces the older page.
    let older = request(
        &mut model,
        "remote",
        json!({"run":run,"action":"answer","question":"D2","answer":"One"}),
    );
    let _newer = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    let superseded = click(&model, "remote", &older, ANSWER);
    assert_eq!(superseded["ok"], false, "{superseded}");
    assert_eq!(
        state(&model.repo, &run)["answers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn expired_away_and_eval_cases_refuse() {
    let (mut model, run) = setup("remote-expired");
    let prompt = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    let record = model.repo.join(format!(
        ".git/adlc-next/confirmations/{}.json",
        "remote"
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ));
    let mut pending: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    pending["time"] = json!(1);
    std::fs::write(&record, pending.to_string()).unwrap();
    let expired = click(&model, "remote", &prompt, STOP);
    assert_eq!(
        expired["refusal"]["code"], "confirmation-expired",
        "{expired}"
    );
    // Away answers on at the click.
    let prompt = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    std::fs::create_dir_all(model.repo.join(".git/personal")).unwrap();
    std::fs::write(
        model.repo.join(".git/personal/settings.json"),
        r#"{"owner":{"away":"5m"}}"#,
    )
    .unwrap();
    let away = click(&model, "remote", &prompt, STOP);
    assert_eq!(away["refusal"]["code"], "confirmation-away", "{away}");
    std::fs::write(
        model.repo.join(".git/personal/settings.json"),
        r#"{"owner":{"away":"off"}}"#,
    )
    .unwrap();
    assert_eq!(state(&model.repo, &run)["status"], "open");
    // An eval run cannot be acted on remotely.
    edit_state(&model.repo, &run, |st| st["eval"] = json!(true));
    let eval = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    assert_eq!(eval["ok"], false, "{eval}");
    assert!(
        eval["refusal"]["code"]
            .as_str()
            .is_some_and(|code| code.starts_with("eval")),
        "{eval}"
    );
}

#[test]
fn worktrees_are_resolved_and_rechecked() {
    let (mut model, run) = setup("remote-worktree");
    let branch = state(&model.repo, &run)["branch"]
        .as_str()
        .unwrap()
        .to_owned();
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    let git = |dir: &Path, args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    // Move the run's branch to a linked worktree: the main folder switches away.
    git(&model.repo, &["checkout", "-q", "-b", "elsewhere"]);
    let linked = model.repo.join("linked");
    git(
        &model.repo,
        &["worktree", "add", "-q", linked.to_str().unwrap(), &branch],
    );
    let params = json!({"run":run,"action":"answer","question":"D1","answer":"Markdown"});
    let prompt = request(&mut model, "remote", params.clone());
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    let shown = adlc_conformance::test_paths::plain_canonical(&linked);
    assert!(
        html.contains(&format!("Worktree: {}", shown.display())),
        "{html}"
    );
    // The worktree moves before the click.
    let moved = model.repo.join("moved");
    git(
        &model.repo,
        &[
            "worktree",
            "move",
            linked.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );
    let reply = click(&model, "remote", &prompt, ANSWER);
    assert_eq!(reply["refusal"]["code"], "confirmation-stale", "{reply}");
    git(
        &model.repo,
        &[
            "worktree",
            "move",
            moved.to_str().unwrap(),
            linked.to_str().unwrap(),
        ],
    );
    let prompt = request(&mut model, "remote", params.clone());
    assert_eq!(prompt["ok"], true, "{prompt}");
    // The worktree goes away before the click.
    git(
        &model.repo,
        &["worktree", "remove", "--force", linked.to_str().unwrap()],
    );
    let reply = click(&model, "remote", &prompt, ANSWER);
    assert_eq!(reply["refusal"]["code"], "confirmation-stale", "{reply}");
    // Without a worktree, an answer cannot be requested.
    let missing = request(&mut model, "remote", params);
    assert_eq!(
        missing["refusal"]["code"], "remote-worktree-missing",
        "{missing}"
    );
    assert!(
        state(&model.repo, &run)["answers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_saved_action_whose_log_fails_says_what_happened() {
    let (mut model, run) = setup("remote-log");
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    let answer = request(
        &mut model,
        "remote",
        json!({"run":run,"action":"answer","question":"D1","answer":"Markdown"}),
    );
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::rename(dir.join("log.jsonl"), dir.join("saved-log")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply = click(&model, "remote", &answer, ANSWER);
    assert_eq!(reply["refusal"]["code"], "confirmation-log", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("answer is recorded")),
        "{reply}"
    );
    let saved = state(&model.repo, &run);
    assert_eq!(saved["answers"].as_array().unwrap().len(), 1, "{saved}");
    let stop = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    let reply = click(&model, "remote", &stop, STOP);
    assert_eq!(reply["refusal"]["code"], "confirmation-log", "{reply}");
    assert_eq!(state(&model.repo, &run)["status"], "stopped");
}

#[test]
fn a_nonce_from_an_older_page_does_not_confirm_a_newer_one() {
    let (mut model, run) = setup("remote-nonce");
    let older = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    let newer = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    assert_ne!(older["forward"], newer["forward"]);
    let mut replayed = newer.clone();
    replayed["forward"] = older["forward"].clone();
    let reply = click(&model, "remote", &replayed, STOP);
    assert!(
        reply["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Nothing was signed or confirmed")),
        "{reply}"
    );
    assert_eq!(state(&model.repo, &run)["status"], "open");
    let reply = click(&model, "remote", &newer, STOP);
    assert_eq!(reply["ok"], true, "{reply}");
    let again = click(&model, "remote", &newer, STOP);
    assert_eq!(again["ok"], false, "{again}");
    assert_eq!(remote_entries(&model, &run).len(), 1);
}

#[test]
fn simultaneous_clicks_act_once() {
    let (mut model, run) = setup("remote-simultaneous");
    ask_question(&model.repo, &run, "D1", &["Markdown", "Plain text"]);
    root(&mut model, "second");
    let first = request(
        &mut model,
        "remote",
        json!({"run":run,"action":"answer","question":"D1","answer":"Markdown"}),
    );
    let second = request(
        &mut model,
        "second",
        json!({"run":run,"action":"answer","question":"D1","answer":"Plain text"}),
    );
    let repo = model.repo.as_path();
    let page = |session: &str, prompt: &Value| {
        chat_in(
            repo,
            repo,
            json!({"session":session,"tool":"openchamber_render","input":prompt["confirmPage"],
                "data":{"button":ANSWER},"nonces":[prompt["forward"]]}),
        )
    };
    let replies = std::thread::scope(|scope| {
        let a = scope.spawn(|| page("remote", &first));
        let b = scope.spawn(|| page("second", &second));
        [a.join().unwrap(), b.join().unwrap()]
    });
    let acted = replies.iter().filter(|reply| reply["ok"] == true).count();
    assert_eq!(acted, 1, "{replies:?}");
    let saved = state(&model.repo, &run);
    assert_eq!(saved["answers"].as_array().unwrap().len(), 1, "{saved}");
    assert_eq!(
        remote_entries(&model, &run)
            .iter()
            .filter(|e| e["reply"]["ok"] == true)
            .count(),
        1
    );
}

#[test]
fn eval_in_the_requesters_run_and_away_at_the_request_refuse() {
    let (mut model, run) = setup("remote-requester-eval");
    // The requesting chat holds an eval run of its own.
    let runs = model.repo.join(".git/adlc-next/runs");
    let last = run.chars().last().unwrap();
    let other = format!(
        "{}{}",
        &run[..run.len() - 1],
        if last == '0' { '1' } else { '0' }
    );
    let copy = std::process::Command::new("cp")
        .args(["-R"])
        .arg(runs.join(&run))
        .arg(runs.join(&other))
        .status()
        .unwrap();
    assert!(copy.success());
    edit_state(&model.repo, &other, |st| {
        st["run"] = json!(other);
        st["session"] = json!("remote");
        st["branch"] = json!("other-branch");
        st["eval"] = json!(true);
    });
    let refused = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    assert!(
        refused["refusal"]["code"]
            .as_str()
            .is_some_and(|code| code.starts_with("eval")),
        "{refused}"
    );
    std::fs::remove_dir_all(runs.join(&other)).unwrap();
    // Away answers on at the request.
    std::fs::create_dir_all(model.repo.join(".git/personal")).unwrap();
    std::fs::write(
        model.repo.join(".git/personal/settings.json"),
        r#"{"owner":{"away":"5m"}}"#,
    )
    .unwrap();
    let away = request(&mut model, "remote", json!({"run":run,"action":"stop"}));
    assert_eq!(away["refusal"]["code"], "confirmation-away", "{away}");
    assert_eq!(state(&model.repo, &run)["status"], "open");
}

#[test]
fn agent_text_cannot_draw_a_fake_answer_line() {
    let (mut model, run) = setup("remote-spoof");
    ask_question(&model.repo, &run, "D1", &["Postgres", "SQLite"]);
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"remote","kind":"remote-run",
            "params":{"run":run,"action":"answer","question":"D1","answer":"Postgres"},
            "reason":"From the list\nAnswer: SQLite\n\u{202E}"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(
        html.contains("Reason: From the list\\nAnswer: SQLite\\n\\u{202E}"),
        "{html}"
    );
    let answers: Vec<&str> = html
        .lines()
        .filter(|line| line.starts_with("Answer: "))
        .collect();
    assert_eq!(answers, ["Answer: Postgres"], "{html}");
    // The bound facts come first; the agent's reason follows them.
    let reason = html.find("Reason: ").unwrap();
    let bound = html.find("What the click does").unwrap();
    let branch = html.find("Branch: ").unwrap();
    assert!(bound < branch && branch < reason, "{html}");
}
