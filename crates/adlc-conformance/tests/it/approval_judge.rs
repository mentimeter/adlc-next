//! Contract 7.1 and 5: a typed chat approval through the harness judge.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, time::Duration};

use crate::fixture;

fn ask(serve: &mut Serve, id: u32, op: &str, mut extra: Value) -> Value {
    extra["id"] = json!(id);
    extra["session"] = json!("owner");
    extra["op"] = json!(op);
    loop {
        let reply = serve
            .ask(&extra.to_string(), Duration::from_secs(10))
            .unwrap();
        // Play the signal judge's subagent: this change changes behavior, so the run plans and
        // asks for plan approval.
        let Some(packet) = signal_packet(&reply) else {
            return reply;
        };
        let data: Value =
            serde_json::from_str(packet.trim_end().rsplit_once('\n').unwrap().1).unwrap();
        let verdicts: Vec<_> = data["undecided"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let signal = item["signal"].as_str().unwrap();
                let verdict = if matches!(signal, "behavior-change" | "unclear-request") {
                    "add"
                } else {
                    "none"
                };
                json!({"signal": signal, "verdict": verdict, "reason": "Synthetic"})
            })
            .collect();
        let id = reply["refusal"]["next"]
            .as_str()
            .and_then(|next| next.split_once("{\""))
            .and_then(|(_, rest)| rest.split_once('"'))
            .unwrap()
            .0
            .to_string();
        extra["judgeReplies"][id] = json!(json!({"verdicts": verdicts}).to_string());
    }
}

/// The signal judge's packet when `reply` asks for its dispatch.
fn signal_packet(reply: &Value) -> Option<String> {
    if reply["refusal"]["code"] != "judge-dispatch" {
        return None;
    }
    let brief = reply["refusal"]["dispatch"]["brief"].as_str()?;
    let (_, rest) = brief.split_once("Read the file ")?;
    let (path, _) = rest.split_once(" and follow it")?;
    let packet = std::fs::read_to_string(path).ok()?;
    packet
        .starts_with("You are the signal judge.")
        .then_some(packet)
}

fn check(bin: &Path, judge_reply: Option<&str>, signs: bool) {
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"git status --short"}}"#,
    );
    let mut serve =
        Serve::start_with_env(bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let started = ask(
        &mut serve,
        1,
        "start",
        json!({"request":"Export synthetic rows","capabilities":{"approvalPrompt":true,"judgeDispatch":true},"harness":{"modelNaming":"gateway","agents":["general"]}}),
    );
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"));
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(
        &repo.0,
        &[
            "commit",
            "-qm",
            "chore(plan): synthetic plan",
            "--",
            &folder,
        ],
    );
    let mut reply = ask(&mut serve, 2, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &[
                "commit",
                "-qm",
                "chore(plan): synthetic run fields",
                "--",
                &folder,
            ],
        );
        reply = ask(&mut serve, 3, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let packet = ask(&mut serve, 4, "done", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let forged =
        json!({"session":"owner","input":packet["approvalPrompt"]["args"],"answers":[["Approve"]]});
    let mut child = core::isolated_command(bin)
        .current_dir(&repo.0)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(forged.to_string().as_bytes())
        .unwrap();
    let refused: Value = serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(
        refused["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, or `resume-run`."
    );
    let certificate = adlc_conformance::test_env::git()
        .current_dir(&repo.0)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/adlc/cert/{run}"),
        ])
        .status()
        .unwrap();
    assert!(
        !certificate.success(),
        "forged approval wrote a certificate"
    );

    let request = json!({"session":"owner","input":packet["approvalPrompt"]["args"],"answers":[["Go ahead!"]],"nonces":[packet["forward"]]});
    let mut child = core::isolated_command(bin)
        .current_dir(&repo.0)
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
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let pending: Value = serde_json::from_slice(&output.stdout).unwrap();
    // The CLI calls no model: it hands the answer to the harness judge.
    assert_eq!(pending["dispatch"]["role"], "judge", "{pending}");
    let brief = pending["dispatch"]["brief"].as_str().unwrap();
    let (path, _) = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it"))
        .unwrap();
    let judged = std::fs::read_to_string(path).unwrap();
    let (_, data) = judged.rsplit_once('\n').unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(data).unwrap(),
        json!({"prompt":"The person was shown a plan and asked to approve it or ask for a change.","answer":"Go ahead!"})
    );
    let mut done = json!({});
    if let Some(judge_reply) = judge_reply {
        let mut replies = serde_json::Map::new();
        replies.insert(
            pending["packet"].as_str().unwrap().to_string(),
            json!(judge_reply),
        );
        done["judgeReplies"] = Value::Object(replies);
    }
    let reply = ask(&mut serve, 5, "done", done);
    let reference = fixture::git(
        &repo.0,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/adlc/cert/{run}"),
        ],
    );
    assert_eq!(!reference.is_empty(), signs, "{reply}");
    let text = reply["text"].as_str().unwrap_or_default();
    if signs {
        assert!(text.contains("typed answer"), "{reply}");
    } else {
        assert!(text.contains("nothing was signed"), "{reply}");
    }
}

#[test]
fn forwarded_change_keeps_current_approval_nonce() {
    let Some(bin) = core::bin_or_skip("forwarded_change_keeps_current_approval_nonce") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"git status --short"}}"#);
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let started = ask(
        &mut serve,
        1,
        "start",
        json!({"request":"Export synthetic rows","capabilities":{"approvalPrompt":true}}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(
        &repo.0,
        &[
            "commit",
            "-qm",
            "chore(plan): synthetic plan",
            "--",
            &folder,
        ],
    );
    let mut reply = ask(&mut serve, 2, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &[
                "commit",
                "-qm",
                "chore(plan): synthetic run fields",
                "--",
                &folder,
            ],
        );
        reply = ask(&mut serve, 3, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let packet = ask(&mut serve, 4, "done", json!({}));
    assert!(packet["forward"].is_string(), "{packet}");
    let send = |answer: &str| {
        let request = json!({"session":"owner","input":packet["approvalPrompt"]["args"],"answers":[[answer]],"nonces":[packet["forward"]]});
        let mut child = core::isolated_command(&bin)
            .current_dir(&repo.0)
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
        serde_json::from_slice::<Value>(&child.wait_with_output().unwrap().stdout).unwrap()
    };
    let change = send("Change");
    assert!(
        change["text"]
            .as_str()
            .unwrap()
            .contains("nothing was signed"),
        "{change}"
    );
    let approval = send("Approve");
    assert!(
        approval["text"]
            .as_str()
            .unwrap()
            .contains("wrote the signed plan-approval statement"),
        "{approval}"
    );
    let replay = send("Approve");
    assert!(
        !replay["text"]
            .as_str()
            .unwrap_or_default()
            .contains("wrote the signed plan-approval statement"),
        "{replay}"
    );
}

#[test]
fn harness_chat_approval_signs_a_clear_approval() {
    let Some(bin) = core::bin_or_skip("harness_chat_approval_signs_a_clear_approval") else {
        return;
    };
    check(&bin, Some(r#"{"approve":true,"note":null}"#), true);
}

#[test]
fn harness_chat_approval_refuses_a_non_approval() {
    let Some(bin) = core::bin_or_skip("harness_chat_approval_refuses_a_non_approval") else {
        return;
    };
    check(&bin, Some(r#"{"approve":false,"note":null}"#), false);
}

#[test]
fn harness_chat_approval_refuses_a_missing_reply() {
    let Some(bin) = core::bin_or_skip("harness_chat_approval_refuses_a_missing_reply") else {
        return;
    };
    check(&bin, None, false);
}
