//! Contract 7.2: native approval pages and their completed render results.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, time::Duration};

#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn ask(serve: &mut Serve, id: u32, op: &str, mut extra: Value) -> Value {
    extra["id"] = json!(id);
    extra["session"] = json!("owner");
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(30))
        .unwrap()
}

fn approval_packet(
    repo: &fixture::Repo,
    serve: &mut Serve,
    capabilities: Value,
) -> (String, Value) {
    approval_packet_with_spec(
        repo,
        serve,
        capabilities,
        include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
}

fn approval_packet_with_spec(
    repo: &fixture::Repo,
    serve: &mut Serve,
    capabilities: Value,
    spec: &str,
) -> (String, Value) {
    let started = ask(
        serve,
        1,
        "start",
        json!({"request":"Export synthetic rows","capabilities":capabilities}),
    );
    let run = started["run"].as_str().unwrap().to_owned();
    let folder = format!(".adlc/changes/{run}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(change.join("spec.md"), spec).unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let mut reply = ask(serve, 2, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &["commit", "-qm", "Synthetic run fields", "--", &folder],
        );
        reply = ask(serve, 3, "done", json!({}));
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let packet = ask(serve, 4, "done", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    (run, packet)
}

fn setup_repo() -> fixture::Repo {
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"git status --short"}}"#,
    );
    repo
}

fn chat(bin: &Path, repo: &Path, request: &Value) -> Value {
    let mut child = core::isolated_command(bin)
        .current_dir(repo)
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
    serde_json::from_slice(&output.stdout).unwrap()
}

fn cert_ref(repo: &fixture::Repo, run: &str) -> String {
    fixture::git(
        &repo.0,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("refs/adlc/cert/{run}"),
        ],
    )
}

#[test]
fn native_page_and_captured_render_envelope_approve_the_plan() {
    let Some(bin) = core::bin_or_skip("native_page_and_captured_render_envelope_approve_the_plan")
    else {
        return;
    };
    let repo = setup_repo();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (run, packet) = approval_packet(
        &repo,
        &mut serve,
        json!({"approvalPage":true,"approvalPrompt":true}),
    );
    let page = &packet["approvalPage"];
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    assert_eq!(page["action"], "render.page", "{packet}");
    assert_eq!(page["parameters"]["title"], "Plan approval", "{packet}");
    assert_eq!(page["parameters"]["awaitAnswer"], true, "{packet}");
    assert!(page["parameters"]["ui"].is_string(), "{packet}");
    assert!(page["parameters"].get("html").is_none(), "{packet}");
    assert!(
        packet["forward"].as_str().is_some_and(|s| !s.is_empty()),
        "{packet}"
    );

    let answer =
        json!({"answered":true,"summary":"Approve","data":{"button":"Approve","values":{}}});
    let content = json!({"schemaVersion":1,"ok":true,"action":"render.page","data":{
        "title":"Plan approval","answer":answer,"note":"The user answered on the page."
    }});
    let request = json!({
        "session":"owner",
        "tool":"openchamber_render",
        "input":page,
        "nonces":[packet["forward"]],
        "content":[{"type":"text","text":content.to_string()}],
        "metadata":{"openchamber":{
            "schemaVersion":1,
            "action":"render.page",
            "description":"Show a page",
            "ok":true,
            "answer":answer
        }}
    });
    assert!(request.get("output").is_none());
    assert!(request.get("data").is_none());
    let before = cert_ref(&repo, &run);

    let mut missing_nonce = request.clone();
    missing_nonce["nonces"] = json!([]);
    let refused = chat(&bin, &repo.0, &missing_nonce);
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .is_some_and(|s| s.contains("Nothing was signed")),
        "{refused}"
    );

    let mut altered_page = request.clone();
    let ui = altered_page["input"]["parameters"]["ui"].as_str().unwrap();
    altered_page["input"]["parameters"]["ui"] = json!(format!("{ui} "));
    let refused = chat(&bin, &repo.0, &altered_page);
    assert_eq!(cert_ref(&repo, &run), before, "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .is_some_and(|s| s.contains("Nothing was signed")),
        "{refused}"
    );

    let approved = chat(&bin, &repo.0, &request);
    assert_eq!(approved["ok"], true, "{approved}");
    assert!(
        approved["text"]
            .as_str()
            .is_some_and(|s| s.contains("wrote the signed plan-approval statement")),
        "{approved}"
    );
    let signed = cert_ref(&repo, &run);
    assert!(!signed.is_empty() && signed != before, "{approved}");
    let reference = format!("refs/adlc/cert/{run}");
    let message = fixture::git(&repo.0, &["show", "-s", "--format=%B", &reference]);
    assert!(message.contains("Adlc-Actor: person"), "{message}");
    assert!(message.contains("Adlc-Approval-Source: chat"), "{message}");
    let statement: Value = serde_json::from_str(&fixture::git(
        &repo.0,
        &["show", &format!("{reference}:statement.json")],
    ))
    .unwrap();
    assert_eq!(
        statement["predicate"]["step"], "plan-approval",
        "{statement}"
    );

    let replay = chat(&bin, &repo.0, &request);
    assert_eq!(cert_ref(&repo, &run), signed, "{replay}");
}

#[test]
fn inline_form_and_later_page_answers_approve_the_plan() {
    let Some(bin) = core::bin_or_skip("inline_form_and_later_page_answers_approve_the_plan") else {
        return;
    };
    for later in [false, true] {
        let repo = setup_repo();
        let mut serve =
            Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
        let (run, packet) = approval_packet(
            &repo,
            &mut serve,
            json!({"approvalPage":true,"approvalPrompt":true}),
        );
        let ui = packet["approvalPage"]["parameters"]["ui"].as_str().unwrap();
        // Shapes copied from captured OpenChamber messages, with synthetic text.
        let mut request = if later {
            let line = json!({"title":"Plan approval","page":ui,"summary":"Approve","data":{"button":"Approve","values":{}}});
            json!({"session":"owner","inbox":{"type":"synthetic","delivery":"steer","payload":{
                "text":format!("<openchamber-page-answer call=\"call-1\" outcome=\"answered\">\n{line}\n</openchamber-page-answer>"),
                "metadata":{"source":"openchamber-page-answer","callId":"call-1","title":"Plan approval","outcome":"answered"}}}})
        } else {
            json!({"session":"owner","inbox":{"type":"synthetic","delivery":"steer","payload":{
                "text":"The user answered the UI block in your previous reply:\n- Approve",
                "metadata":{"openchamberUiBlockAnswer":{"messageId":"msg-form","block":"block-1",
                    "answer":{"picks":[{"button":"Approve"}],"values":{},"skipped":[]}}}}},
                "message":{"type":"assistant","id":"msg-form","content":[{"type":"text","text":format!("Review the plan.\n\n```openui-lang\n{ui}\n```")}]}})
        };
        let before = cert_ref(&repo, &run);
        let refused = chat(&bin, &repo.0, &request);
        assert_eq!(cert_ref(&repo, &run), before, "{refused}");
        request["nonces"] = json!([packet["forward"]]);
        let approved = chat(&bin, &repo.0, &request);
        assert!(
            approved["text"]
                .as_str()
                .is_some_and(|s| s.contains("wrote the signed plan-approval statement")),
            "{approved}"
        );
        assert_ne!(cert_ref(&repo, &run), before, "{approved}");
    }
}

#[test]
fn without_render_capability_only_the_question_prompt_is_returned() {
    let Some(bin) =
        core::bin_or_skip("without_render_capability_only_the_question_prompt_is_returned")
    else {
        return;
    };
    for capabilities in [
        json!({"approvalPrompt":true,"approvalPage":false}),
        json!({"approvalPrompt":true}),
    ] {
        let repo = setup_repo();
        let mut serve =
            Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
        let (_, packet) = approval_packet(&repo, &mut serve, capabilities);
        assert!(packet.get("approvalPage").is_none(), "{packet}");
        assert_eq!(packet["approvalPrompt"]["tool"], "question", "{packet}");
        assert_eq!(
            packet["approvalPrompt"]["args"]["questions"][0]["header"], "Plan approval",
            "{packet}"
        );
        assert!(
            packet["forward"].as_str().is_some_and(|s| !s.is_empty()),
            "{packet}"
        );
    }
}

#[test]
fn a_plan_that_links_the_repository_keeps_its_page_and_falls_back_when_unsafe() {
    let Some(bin) = core::bin_or_skip("approval_page_repository_link_and_fallback") else {
        return;
    };
    let good = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md");
    let linked = good.replace(
        "Keep exported rows readable.",
        "Keep exported rows readable ([issue](https://github.com/example/adlc-next/issues/7)).",
    );
    let repo = setup_repo();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (_, packet) = approval_packet_with_spec(
        &repo,
        &mut serve,
        json!({"approvalPage":true,"approvalPrompt":true}),
        &linked,
    );
    let page = packet["approvalPage"].clone();
    assert!(page["parameters"]["ui"].is_string(), "{packet}");
    let allowed = ask(
        &mut serve,
        5,
        "tool-before",
        json!({"tool":"openchamber_render","args":page}),
    );
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    let mut changed = page.clone();
    changed["parameters"]["title"] = json!("Plan approval (copy)");
    let denied = ask(
        &mut serve,
        6,
        "tool-before",
        json!({"tool":"openchamber_render","args":changed}),
    );
    assert_eq!(denied["decision"], "deny", "{denied}");

    let unsafe_spec = good.replace("Keep exported rows readable.", "Keep refs/adlc readable.");
    let repo = setup_repo();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (_, packet) = approval_packet_with_spec(
        &repo,
        &mut serve,
        json!({"approvalPage":true,"approvalPrompt":true}),
        &unsafe_spec,
    );
    assert!(packet.get("approvalPage").is_none(), "{packet}");
    assert_eq!(packet["approvalPrompt"]["tool"], "question", "{packet}");
}
