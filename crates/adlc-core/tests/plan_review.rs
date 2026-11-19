#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod signing_fixture;
mod support;

use serde_json::{Value, json};
use support::model::{Call, Model};

fn approval_packet(model: &mut Model) -> Value {
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows", "capabilities":{"approvalPrompt":true}}),
    ));
    let run = started["run"].as_str().unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    model.replay(vec![
        Call::write(
            format!(".adlc/changes/{run}/ticket.json"),
            ticket.to_string(),
        ),
        Call::write(
            format!(".adlc/changes/{run}/spec.md"),
            include_str!("../../adlc-ticket/tests/fixtures/specs/good.md"),
        ),
    ]);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
    model.one(Call::send("done"))
}

#[test]
fn off_keeps_the_approval_packet() {
    let mut model = Model::builtin("plan-review-off").with_personal_settings();
    assert!(!model.repo.join(".git/personal/settings.json").exists());
    let packet = approval_packet(&mut model);
    let run = packet["run"].as_str().unwrap();
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let spec = repo.top.join(format!(".adlc/changes/{run}/spec.md"));
    let path = spec.to_string_lossy().replace('\\', "/");
    let placeholder = "<repo>/.adlc/changes/<run>/spec.md";
    let actual = serde_json::to_string_pretty(&packet).unwrap();
    let actual = actual
        .replace(&format!("<{path}>"), placeholder)
        .replace(&path, placeholder)
        .replace(run, "<run>");
    let golden = r####"{
  "approvalPrompt": {
    "args": {
      "questions": [
        {
          "header": "Plan approval",
          "options": [
            {
              "description": "Sign the plan with your git signing key and go on to the build.",
              "label": "Approve"
            },
            {
              "description": "Say what to change. The planner edits the plan, then you approve again.",
              "label": "Change"
            }
          ],
          "question": "### Export rows\n\n#### Intent\nKeep exported rows readable.\n\n#### Done when\n1. Rows are exported.\n2. Empty input works.\n\n#### Behavior choices\n- Rows export as plain text.\n\n#### Out of scope\n- Remote storage.\n\nThe Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it.\n\nApprove this plan? [See the full spec](<repo>/.adlc/changes/<run>/spec.md)."
        }
      ]
    },
    "tool": "question"
  },
  "dispatch": null,
  "id": "r-3",
  "instruction": "Show the core's approval request. If the packet has approvalPrompt, call its tool with its args exactly, so the owner can approve in this chat. Never answer that prompt yourself. If the owner stops that prompt or types approve, nothing is signed: tell them, then call the question tool again with the packet's approvalPrompt args exactly, or ask them to run `adlc-next approve` in their terminal. If there is no approvalPrompt, or if the owner prefers, ask the owner to run `adlc-next approve` in their terminal. Never submit approve with answer. If the owner chooses change, ask what to change using the core's follow-up question and submit the answer word for word. Only then dispatch the planner as given in the packet, then call done for a new approval request. Commit .adlc/changes/<run>/ with `git add -- .adlc/changes/<run>` then `git commit -m \"Plan files\" -- .adlc/changes/<run>`. After the owner approves, call done. If it reports uncommitted-changes, repeat both commands and done; the core updates run fields first.",
  "mayWrite": [
    ".adlc/changes/<run>/**"
  ],
  "ok": true,
  "position": [
    3,
    7
  ],
  "questions": [
    {
      "id": "approval-74500476a1ef",
      "options": [
        "approve",
        "change"
      ],
      "text": "Approve this plan, or choose change.\n\n## Intent\nKeep exported rows readable.\n\n## Done when\nRows are exported.\nEmpty input works.\n\n## Behavior choices\n- Rows export as plain text.\n\n## Out of scope\nRemote storage.\n\nThe Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it."
    }
  ],
  "run": "<run>",
  "step": "plan-approval",
  "waitingFor": "owner"
}"####;
    assert_eq!(actual, golden);
}

#[test]
fn express_settles_approval_and_returns_the_next_step() {
    // The fixed table opens plan-approval even when no risk signal asks for it.
    let mut model = Model::builtin("plan-review-express").with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"approval":{"express":true}}"#,
    )]);
    let packet = approval_packet(&mut model);
    assert_eq!(packet["step"], "test-first", "{packet}");
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    let run = packet["run"].as_str().unwrap();
    let chain = adlc_evidence::read_chain(&model.repo, run).unwrap();
    let [(commit, bytes)] = chain.as_slice() else {
        panic!("expected one approval: {chain:?}");
    };
    let statement: adlc_evidence::Statement = serde_json::from_slice(bytes).unwrap();
    assert_eq!(statement.predicate.step, "plan-approval");
    assert_eq!(
        adlc_evidence::actor(&model.repo, commit).unwrap(),
        "express"
    );
    assert_eq!(
        adlc_evidence::approval_source(&model.repo, commit).unwrap(),
        None
    );
    let message = signing_fixture::git(&model.repo, &["show", "-s", "--format=%B", commit]);
    assert!(!message.contains("Adlc-Approval-Source:"), "{message}");
    assert!(adlc_core::planning::has_approval(&model.repo, run).unwrap());
    let digest = adlc_core::planning::covered_plan(&model.repo, run)
        .unwrap()
        .hash();
    assert_eq!(statement.predicate.evidence[0].digest, digest);
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    let state =
        serde_json::to_value(adlc_core::state::load(&repo.common_dir, run).unwrap()).unwrap();
    assert_eq!(state["answers"][0]["by"], "express");
    assert_eq!(state["answers"][0]["text"], "approve");
    assert!(
        model
            .log(run)
            .iter()
            .any(|event| event["event"] == "plan-approved"
                && event["source"] == "express"
                && event["commit"] == *commit
                && event["digest"] == digest)
    );
    assert_eq!(
        model.one(Call::send("status"))["planApproval"],
        json!({"by":"express","commit":commit,"digest":digest}),
    );
    model.replay(vec![Call::write(
        format!(".adlc/changes/{run}/spec.md"),
        support::planning::SPEC.replace("Remote storage.", "Local caching."),
    )]);
    assert!(
        model
            .one(Call::send("status"))
            .get("planApproval")
            .is_none()
    );
}

#[test]
fn express_uses_the_run_signer() {
    if signing_fixture::isolated("express_uses_the_run_signer") {
        return;
    }
    let mut model = Model::builtin("plan-review-signature").with_personal_settings();
    if !support::signing::ssh(&model.repo) {
        return;
    }
    model.replay(vec![
        Call::write(
            ".git/personal/settings.json",
            r#"{"approval":{"express":true}}"#,
        ),
        Call::write(
            ".adlc/config.json",
            r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
        ),
    ]);
    let packet = approval_packet(&mut model);
    assert_eq!(packet["step"], "test-first", "{packet}");
    let run = packet["run"].as_str().unwrap();
    let chain = adlc_evidence::read_chain(&model.repo, run).unwrap();
    let [(commit, _)] = chain.as_slice() else {
        panic!("expected one approval: {chain:?}");
    };
    assert!(adlc_evidence::signature_shaped(&model.repo, commit).unwrap());
    let verify =
        adlc_evidence::Verify::AllowedSigners(model.repo.join(".git/synthetic-allowed-signers"));
    adlc_evidence::check_chain(&model.repo, run, &verify).unwrap();
}

#[test]
fn a_real_run_with_unclear_request_still_asks_a_person() {
    use std::path::Path;
    use std::time::Duration;
    let repo = support::scratch_repo("express-blocked");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".adlc/config.json");
    let settings = repo.join(".git/settings.json");
    std::fs::write(&settings, r#"{"approval":{"express":true}}"#).unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[("ADLC_NEXT_SETTINGS", settings.to_str().unwrap())],
    )
    .unwrap();
    let mut ask = |request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    };
    let packet = ask(
        json!({"id":"start","session":"owner","op":"start","request":"Export rows","capabilities":{"approvalPrompt":true}}),
    );
    assert_eq!(packet["step"], "plan", "{packet}");
    let run = packet["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    support::planning::commit(&repo, &format!(".adlc/changes/{run}"));
    let mut done = |id| ask(json!({"id":id,"session":"owner","op":"done"}));
    let mut reply = done("plan");
    if support::planning::commit_after_refusal(&repo, &reply) {
        reply = done("plan-retry");
    }
    assert_eq!(reply["step"], "questions", "{reply}");
    let mut reply = done("questions");
    if support::planning::commit_after_refusal(&repo, &reply) {
        reply = done("questions-retry");
    }
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "owner");
    assert_eq!(reply["approvalPrompt"]["tool"], "question");
    let ticket: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".adlc/changes/{run}/ticket.json"))).unwrap(),
    )
    .unwrap();
    assert!(
        ticket["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "unclear-request")
    );
    assert!(
        adlc_evidence::read_chain(&repo, run)
            .unwrap()
            .iter()
            .all(
                |(_, bytes)| serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"]
                    != "plan-approval"
            )
    );
    assert!(
        ask(json!({"id":"status","session":"owner","op":"status"}))
            .get("planApproval")
            .is_none()
    );
}

#[test]
fn eval_keeps_its_own_approval_policy_with_express_on() {
    use std::path::Path;
    use std::time::Duration;
    let repo = support::scratch_repo("express-eval");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".adlc/config.json");
    let settings = repo.join(".git/settings.json");
    std::fs::write(
        &settings,
        r#"{"approval":{"express":true},"planReview":{"team":true}}"#,
    )
    .unwrap();
    let eval_dir = repo.with_extension("eval");
    std::fs::create_dir(&eval_dir).unwrap();
    let eval = eval_dir.canonicalize().unwrap().join("config.json");
    std::fs::write(
        &eval,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}"#,
    )
    .unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        &repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "planning"),
            ("ADLC_NEXT_EVAL", eval.to_str().unwrap()),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let mut ask = |request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    };
    let packet = ask(json!({"id":"start","session":"owner","op":"start","request":"Export rows"}));
    assert_eq!(packet["step"], "plan", "{packet}");
    let run = packet["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    support::planning::commit(&repo, &format!(".adlc/changes/{run}"));
    let mut done = |id| ask(json!({"id":id,"session":"owner","op":"done"}));
    assert_eq!(done("plan")["step"], "questions");
    let reply = done("questions");
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "agent");
    let chain = adlc_evidence::read_chain(&repo, run).unwrap();
    let [(commit, _)] = chain.as_slice() else {
        panic!("expected one eval approval: {chain:?}");
    };
    assert_eq!(adlc_evidence::actor(&repo, commit).unwrap(), "eval");
    assert!(
        ask(json!({"id":"status","session":"owner","op":"status"}))
            .get("planApproval")
            .is_none()
    );
}
