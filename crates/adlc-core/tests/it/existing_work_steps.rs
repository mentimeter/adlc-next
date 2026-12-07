use crate::existing_steps;
use crate::fixture;
use crate::support;
use existing_steps::Run;
use fixture::git;
use serde_json::{Value, json};

#[test]
fn existing_work_steps_are_a_superset_of_normal_checks() {
    if fixture::isolated("existing_work_steps::existing_work_steps_are_a_superset_of_normal_checks")
    {
        return;
    }
    let run = Run::open(true, false, false, false);
    let ticket = run.ticket();
    let steps = ticket["steps"].as_array().unwrap();
    let signals: Value =
        serde_json::from_slice(&std::fs::read(run.dir().join("signals.json")).unwrap()).unwrap();
    assert!(
        signals["reviewers"].to_string().contains("spec-diff"),
        "{signals}"
    );
    // Without a recorded default branch, text still starts a normal run.
    git(
        &run.repo.0,
        &[
            "checkout",
            "-q",
            "-b",
            "normal",
            run.state()["existingWork"]["head"].as_str().unwrap(),
        ],
    );
    git(
        &run.repo.0,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    let models = adlc_models::stub::Stub::start(vec![adlc_models::stub::Response::json(
        200,
        json!({
            "model":"synthetic/judge", "usage":{"prompt_tokens":1,"completion_tokens":1},
            "choices":[{"message":{"content":json!({"verdicts":[
                {"signal":"behavior-change","verdict":"add","reason":"same synthetic diff"},
                {"signal":"unclear-request","verdict":"none","reason":"clear request"}
            ]}).to_string()}}]
        }),
    )]);
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        std::path::Path::new(support::BIN),
        &run.repo.0,
        &[
            (adlc_models::GatewayProvider::BASE_ENV, &models.url()),
            (adlc_models::ApiKey::ENV, "synthetic-model-value"),
        ],
    )
    .unwrap();
    let started = serve.ask(&json!({"op":"start","session":"normal-comparison","request":"Make answer return forty-two"}).to_string(), std::time::Duration::from_secs(30)).unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let normal: Value = serde_json::from_slice(
        &std::fs::read(
            run.repo
                .0
                .join(".git/adlc-next/runs")
                .join(started["run"].as_str().unwrap())
                .join("signals.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(
        normal["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("test-first")),
        "{normal}"
    );
    for step in normal["steps"].as_array().unwrap().iter().filter(|s| {
        matches!(
            s.as_str().unwrap(),
            "plan-approval" | "build" | "static-checks" | "mutation" | "review" | "second-opinion"
        )
    }) {
        assert!(steps.contains(step), "{step}: {ticket}");
    }
    for step in ["base-proof", "plan-approval", "review"] {
        assert!(steps.contains(&json!(step)));
    }
    assert!(!steps.contains(&json!("test-first")));
}

#[test]
fn base_proof_replaces_test_first_and_freezes_tests_before_build() {
    if fixture::isolated(
        "existing_work_steps::base_proof_replaces_test_first_and_freezes_tests_before_build",
    ) {
        return;
    }
    let run = Run::open(true, false, false, false);
    let packet = run.call(&["next"]);
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(!packet["mayWrite"].as_array().unwrap().is_empty());
    assert!(!run.dir().join("frozen.json").exists());
    let packet = run.prove();
    assert_eq!(
        packet["instruction"],
        concat!(
            "Call done. Only change code to make a failing check pass; never change the frozen tests.",
            " Static checks: rust/format runs `git --version` (.adlc/config.json staticChecks);",
            " rust/clippy runs `git --version` (.adlc/config.json staticChecks)."
        )
    );
    assert!(run.dir().join("frozen.json").exists());
    assert!(run.dir().join("ticket-lock.json").exists());
    assert!(run.chain().iter().any(|s| s.predicate.step == "base-proof"));
    assert!(run.chain().iter().all(|s| s.predicate.step != "test-first"));
}

#[test]
fn tests_that_pass_on_base_are_refused_with_next_action() {
    if fixture::isolated(
        "existing_work_steps::tests_that_pass_on_base_are_refused_with_next_action",
    ) {
        return;
    }
    let run = Run::open(true, false, true, false);
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("The tests pass on the base, so they prove nothing."),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("fails without the change"),
        "{reply}"
    );
    assert_eq!(run.state()["flail"]["base-proof"], 1);
    assert!(!run.dir().join("frozen.json").exists());
}

#[test]
fn red_base_is_refused_not_counted_as_proof() {
    if fixture::isolated("existing_work_steps::red_base_is_refused_not_counted_as_proof") {
        return;
    }
    let run = Run::open(true, true, false, false);
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("base"),
        "{reply}"
    );
    assert!(!run.dir().join("frozen.json").exists());
    assert!(run.chain().iter().all(|s| s.predicate.step != "base-proof"));
}

#[test]
fn approved_config_only_existing_work_reaches_build_without_test_proof() {
    if fixture::isolated(
        "existing_work_steps::approved_config_only_existing_work_reaches_build_without_test_proof",
    ) {
        return;
    }
    let run = Run::open_config_only(true);
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(
        !reply["notice"].to_string().contains("scoped test command"),
        "{reply}"
    );
    assert!(
        adlc_packs::steps::statement_test_scope(&run.repo.0, &run.dir())
            .unwrap()
            .is_some()
    );
    let statement = run
        .chain()
        .into_iter()
        .find(|s| s.predicate.step == "base-proof")
        .unwrap();
    assert!(
        statement
            .predicate
            .evidence
            .iter()
            .all(|e| e.name != "test-scope")
    );
    let proof = run.evidence("base-proof", "base-proof");
    assert_eq!(proof["kind"], "config-only-no-test");
    assert!(proof["runA"].is_null() && proof["runB"].is_null() && proof["runC"].is_null());
    assert_eq!(proof["testPathCount"], 0);
    let frozen: Value =
        serde_json::from_slice(&std::fs::read(run.dir().join("frozen.json")).unwrap()).unwrap();
    assert!(frozen.to_string().contains(".adlc/config.json"));
    assert!(frozen.to_string().contains("ticket.json"));
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert!(
        reply["notice"].to_string().contains("scoped test command"),
        "{reply}"
    );
    assert!(
        run.chain()
            .iter()
            .find(|s| s.predicate.step == "build")
            .unwrap()
            .predicate
            .evidence
            .iter()
            .any(|e| e.name == "test-scope")
    );
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "mutation", "{reply}");
    assert!(
        !reply["notice"].to_string().contains("scoped test command"),
        "{reply}"
    );
    assert!(
        run.chain()
            .iter()
            .find(|s| s.predicate.step == "static-checks")
            .unwrap()
            .predicate
            .evidence
            .iter()
            .all(|e| e.name != "test-scope")
    );
    run.repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 9 }\n");
    let reply = run.call(&["done"]);
    assert!(reply["refusal"].is_object(), "{reply}");
}

fn remove_raw_evidence(run: &Run) {
    for (reference, _) in adlc_evidence::local_refs(&run.repo.0, &run.id).unwrap() {
        if reference.starts_with("refs/adlc/evidence/") {
            git(&run.repo.0, &["update-ref", "-d", &reference]);
        }
    }
}

#[test]
fn legacy_base_proof_survives_missing_raw_evidence_when_freeze_is_independently_verified() {
    if fixture::isolated(
        "existing_work_steps::legacy_base_proof_survives_missing_raw_evidence_when_freeze_is_independently_verified",
    ) {
        return;
    }
    for required in [true, false] {
        let run = Run::open(required, false, false, false);
        run.prove();
        remove_raw_evidence(&run);
        let reply = run.call(&["done"]);
        assert_eq!(reply["step"], "static-checks", "{reply}");
    }
}

#[test]
fn missing_raw_evidence_never_waives_tests_or_accepts_a_broken_freeze() {
    if fixture::isolated(
        "existing_work_steps::missing_raw_evidence_never_waives_tests_or_accepts_a_broken_freeze",
    ) {
        return;
    }
    let config = Run::open_config_only(true);
    config.prove();
    remove_raw_evidence(&config);
    let reply = config.call(&["done"]);
    assert!(reply["refusal"].is_object(), "{reply}");
    assert!(config.chain().iter().all(|s| s.predicate.step != "build"));

    let legacy = Run::open(false, false, false, false);
    legacy.prove();
    remove_raw_evidence(&legacy);
    std::fs::write(legacy.dir().join("frozen.json"), r#"{"files":[]}"#).unwrap();
    let reply = legacy.call(&["done"]);
    assert!(reply["refusal"].is_object(), "{reply}");
    assert!(legacy.chain().iter().all(|s| s.predicate.step != "build"));
}

#[test]
fn config_only_proof_rechecks_approval_and_history_after_freeze() {
    if fixture::isolated(
        "existing_work_steps::config_only_proof_rechecks_approval_and_history_after_freeze",
    ) {
        return;
    }
    let stale = Run::open_config_only(true);
    assert_eq!(stale.call(&["done"])["step"], "build");
    let path = format!(".adlc/changes/{}/spec.md", stale.id);
    let text = std::fs::read_to_string(stale.repo.0.join(&path)).unwrap();
    stale.repo.commit(
        &path,
        &text.replace(
            "The existing checks cover the configuration.",
            "The revised checks cover the configuration.",
        ),
    );
    let reply = stale.call(&["done"]);
    assert_ne!(reply["step"], "static-checks", "{reply}");
    assert!(stale.chain().iter().all(|s| s.predicate.step != "build"));

    let restored = Run::open_config_only(true);
    assert_eq!(restored.call(&["done"])["step"], "build");
    restored.repo.commit("src/lib.rs", "temporary change\n");
    restored
        .repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 0 }\n");
    let reply = restored.call(&["done"]);
    assert_ne!(reply["step"], "static-checks", "{reply}");
    assert!(restored.chain().iter().all(|s| s.predicate.step != "build"));
}

#[test]
fn config_only_proof_requires_current_person_approval_and_no_mixed_work() {
    if fixture::isolated(
        "existing_work_steps::config_only_proof_requires_current_person_approval_and_no_mixed_work",
    ) {
        return;
    }
    let unapproved = Run::open_config_only(false);
    let reply = unapproved.call(&["done"]);
    assert_ne!(reply["step"], "build", "{reply}");
    assert!(!unapproved.dir().join("frozen.json").exists());
    assert!(
        unapproved
            .chain()
            .iter()
            .all(|s| s.predicate.step != "base-proof")
    );

    let stale = Run::open_config_only(true);
    let path = format!(".adlc/changes/{}/spec.md", stale.id);
    let text = std::fs::read_to_string(stale.repo.0.join(&path)).unwrap();
    stale.repo.commit(
        &path,
        &text.replace(
            "The existing checks cover the configuration.",
            "The existing checks cover a revised configuration.",
        ),
    );
    let reply = stale.call(&["done"]);
    assert_ne!(reply["step"], "build", "{reply}");
    assert!(!stale.dir().join("frozen.json").exists());
    assert!(
        stale
            .chain()
            .iter()
            .all(|s| s.predicate.step != "base-proof")
    );

    let mixed = Run::open_config_only(true);
    mixed
        .repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 9 }\n");
    let reply = mixed.call(&["done"]);
    assert_ne!(reply["step"], "build", "{reply}");
    assert!(!mixed.dir().join("frozen.json").exists());
    assert!(
        mixed
            .chain()
            .iter()
            .all(|s| s.predicate.step != "base-proof")
    );
    for (path, original) in [
        (".gitignore", "/target/\n"),
        ("src/lib.rs", "pub fn answer() -> u32 { 0 }\n"),
    ] {
        let restored = Run::open_config_only(true);
        restored.repo.commit(path, "temporary change\n");
        restored.repo.commit(path, original);
        let reply = restored.call(&["done"]);
        assert_ne!(reply["step"], "build", "{reply}");
        assert!(!restored.dir().join("frozen.json").exists());
        assert!(
            restored
                .chain()
                .iter()
                .all(|s| s.predicate.step != "base-proof")
        );
    }
}

#[test]
fn no_tests_required_base_proof_only_freezes() {
    if fixture::isolated("existing_work_steps::no_tests_required_base_proof_only_freezes") {
        return;
    }
    let run = Run::open(false, false, false, false);
    assert!(!run.dir().join("frozen.json").exists());
    run.prove();
    let proof = run.evidence("base-proof", "base-proof");
    assert_eq!(proof["kind"], "no-tests-required");
    assert!(proof["runA"].is_null());
    assert!(proof["runB"].is_null());
    assert!(proof["runC"].is_null());
    assert!(!run.dir().join("output/base-proof/run-a.log").exists());
    let frozen = std::fs::read_to_string(run.dir().join("frozen.json")).unwrap();
    assert!(frozen.contains(".adlc/config.json"));
    assert!(frozen.contains("ticket.json"));
    assert!(
        !run.ticket()["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("mutation"))
    );
}

#[test]
fn build_after_base_proof_keeps_frozen_tests_frozen() {
    if fixture::isolated("existing_work_steps::build_after_base_proof_keeps_frozen_tests_frozen") {
        return;
    }
    let run = Run::open(true, false, false, false);
    run.prove();
    run.repo.commit(
        "tests/expected.rs",
        "#[test]\nfn expected() { assert!(true); }\n",
    );
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(reply["refusal"].to_string().contains("frozen"), "{reply}");
    run.repo.commit("tests/expected.rs", existing_steps::TEST);
    run.repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 1 }\n");
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let reply = run.call(&["next"]);
    assert_eq!(reply["dispatch"]["role"], "builder", "{reply}");
    assert!(
        reply["dispatch"]["brief"].to_string().contains("frozen"),
        "{reply}"
    );
    run.repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 42 }\n");
    assert_eq!(run.call(&["done"])["step"], "static-checks");
}

#[test]
fn base_proof_statement_has_base_proof_evidence_and_existing_work_evidence() {
    if fixture::isolated(
        "existing_work_steps::base_proof_statement_has_base_proof_evidence_and_existing_work_evidence",
    ) {
        return;
    }
    let run = Run::open(true, false, false, true);
    let reply = run.prove();
    assert!(
        reply["notice"]
            .to_string()
            .contains("Step `base-proof` ran the scoped test command"),
        "{reply}"
    );
    let proof = run.evidence("base-proof", "base-proof");
    assert_eq!(proof["schema"], "adlc.base-proof/1");
    assert_eq!(proof["base"], run.base);
    assert_eq!(proof["runA"], 0);
    assert_ne!(proof["runB"], 0);
    assert!(proof["runC"].is_null());
    assert_eq!(proof["testPaths"], json!(["tests/expected.rs"]));
    assert_eq!(
        run.evidence("base-proof", "test-scope"),
        json!({"command":"cargo test --offline","paths":["src/**","tests/**"]})
    );
    let mut expected = run.ticket()["existingWork"].clone();
    expected["schema"] = json!("adlc.existing-work/1");
    assert_eq!(run.evidence("base-proof", "existing-work"), expected);
    assert!(!expected.to_string().contains("description"));
}

#[test]
fn certificate_carries_existing_work_evidence_and_signal() {
    if fixture::isolated(
        "existing_work_steps::certificate_carries_existing_work_evidence_and_signal",
    ) {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.finish(false);
    assert_eq!(
        run.evidence("certificate", "existing-work"),
        run.evidence("base-proof", "existing-work")
    );
    assert!(
        run.chain()
            .iter()
            .all(|s| s.predicate.signals.contains(&"existing-work".into()))
    );
}

#[test]
fn certificate_records_owner_kind_and_no_test_first() {
    if fixture::isolated("existing_work_steps::certificate_records_owner_kind_and_no_test_first") {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.finish(false);
    assert_eq!(
        run.evidence("certificate", "existing-work")["owner"]["kind"],
        "runner"
    );
    assert!(run.chain().iter().all(|s| s.predicate.step != "test-first"));
}

#[test]
fn existing_work_signal_cannot_be_dropped_from_state_to_get_test_first() {
    if fixture::isolated(
        "existing_work_steps::existing_work_signal_cannot_be_dropped_from_state_to_get_test_first",
    ) {
        return;
    }
    let run = Run::open(true, false, false, false);
    run.prove();
    let mut state = run.state();
    state.as_object_mut().unwrap().remove("existingWork");
    std::fs::write(run.dir().join("state.json"), state.to_string()).unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "signals-state", "{reply}");
    assert!(run.chain().iter().all(|s| s.predicate.step != "test-first"));
    assert_eq!(git(&run.repo.0, &["status", "--porcelain"]), "");
}

#[test]
fn missing_base_proof_statement_cannot_use_the_freeze_cache_for_build() {
    if fixture::isolated(
        "existing_work_steps::missing_base_proof_statement_cannot_use_the_freeze_cache_for_build",
    ) {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.prove();
    let reference = format!("refs/adlc/cert/{}", run.id);
    let parent = git(&run.repo.0, &["rev-parse", &format!("{reference}^")]);
    git(&run.repo.0, &["update-ref", &reference, &parent]);
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .to_string()
            .contains("no passing base-proof statement"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .to_string()
            .contains("finish base-proof before build"),
        "{reply}"
    );
}

#[test]
fn deleting_the_freeze_and_ticket_seal_after_base_proof_is_refused() {
    if fixture::isolated(
        "existing_work_steps::deleting_the_freeze_and_ticket_seal_after_base_proof_is_refused",
    ) {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.prove();
    for name in ["frozen.json", "ticket-seal.json"] {
        std::fs::remove_file(run.dir().join(name)).unwrap();
    }
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(reply["refusal"].to_string().contains("ticket"), "{reply}");
    assert!(run.chain().iter().all(|s| s.predicate.step != "build"));
}
