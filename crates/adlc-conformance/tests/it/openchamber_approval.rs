//! Contract 7.2: the plan approval in OpenChamber: the plan once in the reply text, the spec
//! opened, and the one-line approval prompt. No approval page.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, time::Duration};

use crate::fixture;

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
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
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
    let run_folder = adlc_evidence::run_folder::name(&run, None);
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
    std::fs::write(change.join("spec.md"), spec).unwrap();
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
    let mut reply = ask(serve, 2, "done", json!({}));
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
fn openchamber_run_shows_the_plan_once_and_the_one_line_prompt_approves() {
    let Some(bin) =
        core::bin_or_skip("openchamber_run_shows_the_plan_once_and_the_one_line_prompt_approves")
    else {
        return;
    };
    let repo = setup_repo();
    let settings = repo.0.join(".git/personal/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, r#"{"planReview":{"showSpec":"both"}}"#).unwrap();
    let settings = settings.to_string_lossy().into_owned();
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", &settings),
        ],
    )
    .unwrap();
    // OpenCode under OpenChamber reports both capabilities.
    let (run, packet) = approval_packet(
        &repo,
        &mut serve,
        json!({"approvalPage":true,"approvalPrompt":true}),
    );
    assert!(packet.get("approvalPage").is_none(), "{packet}");
    let input = packet["approvalPrompt"]["args"].clone();
    let question = &input["questions"][0];
    assert_eq!(question["header"], "Plan approval", "{packet}");
    let line = question["question"].as_str().unwrap();
    // The question holds the plan summary and the spec link, so it stands alone when the
    // agent does not post the reply text.
    assert!(line.starts_with("## "), "{line}");
    assert!(!line.contains("Approve this plan?"), "{line}");
    assert!(line.contains("Keep exported rows readable."), "{line}");
    assert!(line.contains("### Done when\n- "), "{line}");
    let spec = packet["openSpec"]["path"].as_str().unwrap();
    let linked = if cfg!(windows) {
        spec.replace('\\', "/")
    } else {
        spec.to_owned()
    };
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    assert!(spec.ends_with(&format!("{run_folder}/spec.md")), "{packet}");
    assert!(
        line.contains(&format!("[See full spec]({linked})"))
            || line.contains(&format!("[See full spec](<{linked}>)")),
        "{line}"
    );
    assert!(
        packet["approvalPrompt"]["id"]
            .as_str()
            .is_some_and(|id| id.ends_with("-1")),
        "{packet}"
    );
    // The reply text holds the plan once, the spec link and no machine ids.
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains("Keep exported rows readable."), "{text}");
    assert!(
        text.contains("This approval does not cover the Appendix."),
        "{text}"
    );
    assert!(
        text.contains("If no buttons show, reply `approve` here or say what to change."),
        "{text}"
    );
    let visible = text.replace(&linked, "");
    let nonce = packet["forward"].as_str().unwrap();
    for id in [
        packet["questions"][0]["id"].as_str().unwrap(),
        nonce,
        run.as_str(),
        "sha256:",
    ] {
        assert!(!visible.contains(id), "{id}: {text}");
        assert!(!line.replace(&linked, "").contains(id), "{id}: {line}");
    }

    let request = json!({"session":"owner","input":input,"answers":[["Approve"]],"nonces":[nonce]});
    let before = cert_ref(&repo, &run);
    let mut missing_nonce = request.clone();
    missing_nonce["nonces"] = json!([]);
    let mut reworded = request.clone();
    reworded["input"]["questions"][0]["question"] = json!("Approve this plan?");
    let mut page = request.clone();
    page["tool"] = json!("openchamber_render");
    page["input"] = json!({"action":"render.page","parameters":{"title":"Plan approval","html":"<p>Plan</p>","awaitAnswer":true}});
    page["data"] = json!({"button":"Approve"});
    for refused in [missing_nonce, reworded, page] {
        let reply = chat(&bin, &repo.0, &refused);
        assert_eq!(cert_ref(&repo, &run), before, "{refused}: {reply}");
    }

    let approved = chat(&bin, &repo.0, &request);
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

    let replay = chat(&bin, &repo.0, &request);
    assert_eq!(cert_ref(&repo, &run), signed, "{replay}");
}

#[test]
fn a_reworded_prompt_is_denied_with_the_next_action_and_a_drawn_page_passes() {
    let Some(bin) = core::bin_or_skip(
        "a_reworded_prompt_is_denied_with_the_next_action_and_a_drawn_page_passes",
    ) else {
        return;
    };
    let repo = setup_repo();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
    let (_, packet) = approval_packet(
        &repo,
        &mut serve,
        json!({"approvalPage":true,"approvalPrompt":true}),
    );
    let exact = packet["approvalPrompt"]["args"].clone();
    let mut reworded = exact.clone();
    reworded["questions"][0]["question"] = json!("Do you approve the plan?");
    let mut options = exact.clone();
    options["questions"][0]["options"][0]["description"] = json!("Approve it.");
    let planner = json!({"questions":[{"question":"CSV or TSV?","header":"D1","options":[{"label":"CSV"},{"label":"TSV"}]}]});
    // (tool, args, decision)
    for (id, (tool, args, decision)) in [
        ("question", exact, "allow"),
        ("question", reworded, "deny"),
        ("question", options, "deny"),
        ("question", planner, "allow"),
        (
            "openchamber_render",
            json!({"action":"render.page","parameters":{"title":"Plan approval","html":"<p>Plan</p>","awaitAnswer":true}}),
            "allow",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let reply = ask(
            &mut serve,
            10 + id as u32,
            "tool-before",
            json!({"tool":tool,"args":args}),
        );
        assert_eq!(reply["decision"], decision, "{args}: {reply}");
        if decision == "deny" {
            let next = reply["next"].as_str().unwrap();
            assert!(
                next.contains("`question` tool") && next.contains("`approvalPrompt` args unchanged"),
                "{args}: {reply}"
            );
        }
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
fn a_plan_that_names_signing_words_still_gets_the_one_line_prompt() {
    let Some(bin) =
        core::bin_or_skip("a_plan_that_names_signing_words_still_gets_the_one_line_prompt")
    else {
        return;
    };
    let good = include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md");
    for intent in [
        "Keep exported rows readable ([issue](https://github.com/example/adlc-next/issues/7)).",
        "Keep refs/adlc readable.",
    ] {
        let spec = good.replace("Keep exported rows readable.", intent);
        let repo = setup_repo();
        let mut serve =
            Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "builtin")]).unwrap();
        let (_, packet) = approval_packet_with_spec(
            &repo,
            &mut serve,
            json!({"approvalPage":true,"approvalPrompt":true}),
            &spec,
        );
        assert!(packet.get("approvalPage").is_none(), "{packet}");
        let prompt = packet["approvalPrompt"].clone();
        assert_eq!(prompt["tool"], "question", "{packet}");
        let allowed = ask(
            &mut serve,
            5,
            "tool-before",
            json!({"tool":"question","args":prompt["args"]}),
        );
        assert_eq!(allowed["decision"], "allow", "{intent}: {allowed}");
    }
}
