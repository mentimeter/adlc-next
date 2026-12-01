//! Contract 7.2 and 7.4: chat approval through System One.
use adlc_conformance::core::{self, Serve};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn ask(serve: &mut Serve, id: u32, op: &str, mut extra: Value) -> Value {
    extra["id"] = json!(id);
    extra["session"] = json!("owner");
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(10))
        .unwrap()
}

// A normal binary requires HTTPS. This test-only curl shim forwards the
// loopback URL over HTTP to the stub, keeping the rest of the request intact.
fn curl_shim(repo: &Path) -> PathBuf {
    let source = repo.join(".git/curl_fixture.rs");
    let program = repo.join(format!(".git/curl_fixture{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(
        &source,
        r#"fn main() {
    let args = std::env::args_os().skip(1).map(|arg| {
        let text = arg.to_string_lossy();
        if let Some(rest) = text.strip_prefix("https://127.0.0.1:") {
            format!("http://127.0.0.1:{rest}").into()
        } else {
            arg
        }
    });
    let status = std::process::Command::new("curl").args(args).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}"#,
    )
    .unwrap();
    let output = Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(&program)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    program
}

fn check(bin: &Path, response: Response, signs: bool, model: &str, suffix: &str) {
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
        json!({"request":"Export synthetic rows","capabilities":{"approvalPrompt":true}}),
    );
    let run = started["run"].as_str().unwrap();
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
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let mut reply = ask(&mut serve, 2, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &["commit", "-qm", "Synthetic run fields", "--", &folder],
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
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
    let certificate = std::process::Command::new("git")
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

    let endpoint = Stub::start(vec![response]);
    let gateway = Stub::start(vec![Response::json(200, json!({"unused":true}))]);
    let curl = curl_shim(&repo.0);
    let key = ["synthetic", "endpoint", &std::process::id().to_string()].join("-");
    let request = json!({"session":"owner","input":packet["approvalPrompt"]["args"],"answers":[["Go ahead!"]],"nonces":[packet["forward"]]});
    let mut child = core::isolated_command(bin)
        .current_dir(&repo.0)
        .args(["approve", "--chat"])
        .env(
            "ADLC_JUDGE_URL",
            format!("{}{suffix}", endpoint.url().trim_end_matches("/v1"))
                .replacen("http://", "https://", 1),
        )
        .env("ADLC_CURL", curl)
        .env("ADLC_JUDGE_API_KEY", &key)
        .env("ADLC_JUDGE_MODEL", model)
        .env("AI_GATEWAY_API_KEY", &key)
        .env("ADLC_AI_GATEWAY_URL", gateway.url())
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
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1, "{reply}");
    assert_eq!(requests[0].path, "/v1/systemone");
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(
        body["model"],
        if model.trim().is_empty() {
            "jev-latest"
        } else {
            model
        }
    );
    let state: Value = serde_json::from_str(body["state"].as_str().unwrap()).unwrap();
    assert_eq!(
        state,
        json!({"prompt":"The person was shown a plan and asked to approve it or ask for a change.","answer":"Go ahead!"})
    );
    let questions = body["questions"].as_object().unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions["approve"]["type"], "noul");
    assert!(gateway.requests().is_empty());
    assert!(gateway.catalogue_requests().is_empty());
    let reference = fixture::git(
        &repo.0,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/adlc/cert/{run}"),
        ],
    );
    assert_eq!(!reference.is_empty(), signs, "{reply}");
    if !signs {
        assert!(
            reply["text"]
                .as_str()
                .unwrap()
                .contains("nothing was signed"),
            "{reply}"
        );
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
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let mut reply = ask(&mut serve, 2, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &["commit", "-qm", "Synthetic run fields", "--", &folder],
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

fn response(probability: f64) -> Response {
    Response::json(
        200,
        json!({"model":"jev-latest","answers":{"approve":{"type":"noul","noul":probability}},"usage":{"input_tokens":1,"output_tokens":1}}),
    )
}

#[test]
fn system_one_chat_approval_signs_at_095() {
    let Some(bin) = core::bin_or_skip("system_one_chat_approval_signs_at_095") else {
        return;
    };
    check(&bin, response(0.95), true, "acme/endpoint", "/v1");
}

#[test]
fn system_one_chat_approval_empty_model_uses_default() {
    let Some(bin) = core::bin_or_skip("system_one_chat_approval_empty_model_uses_default") else {
        return;
    };
    check(&bin, response(0.95), true, "", "/v1");
}

#[test]
fn system_one_chat_approval_full_endpoint_url_is_normalized() {
    let Some(bin) = core::bin_or_skip("system_one_chat_approval_full_endpoint_url_is_normalized")
    else {
        return;
    };
    check(
        &bin,
        response(0.95),
        true,
        "acme/endpoint",
        "/v1/systemone/",
    );
}

#[test]
fn system_one_chat_approval_refuses_at_05() {
    let Some(bin) = core::bin_or_skip("system_one_chat_approval_refuses_at_05") else {
        return;
    };
    check(&bin, response(0.5), false, "acme/endpoint", "/v1");
}

#[test]
fn system_one_chat_approval_refuses_http_500_without_fallback() {
    let Some(bin) = core::bin_or_skip("system_one_chat_approval_refuses_http_500_without_fallback")
    else {
        return;
    };
    check(
        &bin,
        Response::text(500, "unavailable".into()),
        false,
        "acme/endpoint",
        "/v1",
    );
}
