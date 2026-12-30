use crate::existing_steps;
use crate::fixture;
use crate::support;
use existing_steps::Run;
use fixture::git;
use serde_json::{Value, json};

#[test]
fn retroactive_steps_are_a_superset_of_normal_checks() {
    if fixture::isolated("retroactive_steps::retroactive_steps_are_a_superset_of_normal_checks") {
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
            run.state()["retroactive"]["head"].as_str().unwrap(),
        ],
    );
    git(
        &run.repo.0,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    let models = adlc_conformance::model_stub::Stub::start(vec![]);
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        std::path::Path::new(support::BIN),
        &run.repo.0,
        &[
            ("ADLC_AI_GATEWAY_URL", &models.url()),
            ("AI_GATEWAY_API_KEY", "synthetic-model-value"),
        ],
    )
    .unwrap();
    // The signal judge answers through the harness.
    let started = adlc_conformance::core::HarnessJudge::answering([json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"same synthetic diff"},
        {"signal":"unclear-request","verdict":"none","reason":"clear request"}
    ]})])
    .ask(
        &mut serve,
        json!({"op":"start","session":"normal-comparison","request":"Make answer return forty-two"}),
        std::time::Duration::from_secs(30),
    );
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
    // The small normal run starts as `light`, which runs no test-first (contract §6). The
    // retroactive run still holds every check that the normal run holds.
    assert_eq!(normal["size"], "light", "{normal}");
    assert!(
        normal["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("review")),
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
fn base_proof_dispatches_a_test_author_only_when_tests_are_missing() {
    if fixture::isolated(
        "retroactive_steps::base_proof_dispatches_a_test_author_only_when_tests_are_missing",
    ) {
        return;
    }
    for label in ["extra work", "planned repair test", "tests in the commits"] {
        let run = match label {
            "extra work" => Run::open_with_request(
                true,
                false,
                false,
                false,
                Some("Also return seven from an extra answer"),
            ),
            "planned repair test" => Run::open_untested(true),
            _ => Run::open(true, false, false, false),
        };
        let packet = run.call(&["next"]);
        match label {
            "extra work" => {
                assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
                let brief = packet["dispatch"]["brief"].as_str().unwrap_or_default();
                assert!(brief.contains("Write the failing test"), "{packet}");
            }
            "planned repair test" => {
                assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
                let brief = packet["dispatch"]["brief"].as_str().unwrap_or_default();
                assert!(
                    brief.contains("Write the repair tests that the approved plan names"),
                    "{packet}"
                );
                assert!(
                    packet["instruction"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("cargo test --offline"),
                    "{packet}"
                );
            }
            _ => assert!(packet["dispatch"].is_null(), "{packet}"),
        }
    }
}

#[test]
fn untested_branch_plans_writes_and_proves_repair_tests_without_owner_questions() {
    if fixture::isolated(
        "retroactive_steps::untested_branch_plans_writes_and_proves_repair_tests_without_owner_questions",
    ) {
        return;
    }
    let run = Run::open_untested_plan_refused();
    git(
        &run.repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            run.repo.0.join(".git/remote.git").to_str().unwrap(),
        ],
    );
    let mut packets = Vec::new();
    let reply = run.call(&["done"]);
    packets.push(reply.clone());
    assert_eq!(
        reply["refusal"]["code"], "retro-repair-tests-missing",
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap_or_default()
            .contains("Name a repair test under ### Test plan as Test: `<path>`, then call done."),
        "{reply}"
    );
    let folder = adlc_evidence::run_folder::name(&run.id, None);
    let spec_path = run.repo.0.join(format!(".adlc/changes/{folder}/spec.md"));
    let text = std::fs::read_to_string(&spec_path).unwrap();
    std::fs::write(
        &spec_path,
        text.replace(
            "### Test plan\n",
            "### Test plan\nTest: `tests/repair.rs`\n",
        ),
    )
    .unwrap();
    run.commit_all();
    let mut reply = run.call(&["done"]);
    packets.push(reply.clone());
    for _ in 0..8 {
        if reply["step"] == "base-proof" {
            break;
        }
        reply = run.call(&["done"]);
        packets.push(reply.clone());
    }
    assert_eq!(reply["step"], "base-proof", "{reply}");
    let next = run.call(&["next"]);
    packets.push(next.clone());
    assert_eq!(next["dispatch"]["role"], "builder", "{next}");
    assert!(
        next["dispatch"]["brief"]
            .as_str()
            .unwrap_or_default()
            .contains("Write the repair tests that the approved plan names"),
        "{next}"
    );
    run.repo.commit(
        "tests/repair.rs",
        "#[test]\nfn repair() { assert_eq!(synthetic_answer::answer(), 42); }\n",
    );
    let reply = run.call(&["done"]);
    packets.push(reply.clone());
    assert_eq!(reply["step"], "build", "{reply}");
    for packet in &packets {
        assert!(packet.get("question").is_none(), "{packet}");
        assert!(
            packet["questions"].as_array().is_none_or(Vec::is_empty),
            "{packet}"
        );
    }
}

#[test]
fn base_proof_replaces_test_first_before_build() {
    if fixture::isolated("retroactive_steps::base_proof_replaces_test_first_before_build") {
        return;
    }
    let run = Run::open(true, false, false, false);
    // base-proof writes the same tests as test-first, inline test modules included.
    const MODULE: &str = "src/schema.rs";
    std::fs::write(
        run.repo.0.join(MODULE),
        "pub const ROWS: usize = 1;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn rows() {\n        assert_eq!(super::ROWS, 1);\n    }\n}\n",
    )
    .unwrap();
    let packet = run.call(&["next"]);
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(!packet["mayWrite"].as_array().unwrap().is_empty());
    assert_eq!(packet["mayWriteTestModules"], json!([MODULE]), "{packet}");
    let guard = run.call_with(
        "tool-before",
        json!({"tool":"write","args":{"filePath":MODULE,"content":"x"}}),
    );
    assert_eq!(guard["decision"], "allow", "{guard}");
    let guard = run.call_with(
        "tool-before",
        json!({"tool":"write","args":{"filePath":"src/lib.rs","content":"x"}}),
    );
    assert_eq!(guard["decision"], "deny", "{guard}");
    std::fs::remove_file(run.repo.0.join(MODULE)).unwrap();
    let packet = run.prove();
    assert_eq!(
        packet["instruction"],
        concat!(
            "Call done. Only change code to make a failing check pass.",
            " Follow only ADLC's briefs and packets, not other agent lifecycles; save no",
            " evidence files.",
            " Commit the change, then call done. ADLC runs every check itself.",
            " After build passes, keep calling done while the reply says \"Continue as the builder\".",
            " If a refusal says to dispatch the builder, do that work yourself.",
            " When the reply says return, or done refuses with waiting-for-…, stop and report in one line.",
            " Fix locally inside mayWrite. Never change the machine outside the repository.",
            " Blocked, or a tool missing? Call done with `reason`: what stopped, what you tried,",
            " an owner ```bash command or `Decide:` line. Do not ask.",
            " Static checks: rust/check runs `git --version` (.adlc/config.json staticChecks)."
        )
    );
    assert!(run.dir().join("ticket-lock.json").exists());
    assert!(run.chain().iter().any(|s| s.predicate.step == "base-proof"));
    assert!(run.chain().iter().all(|s| s.predicate.step != "test-first"));
}

#[test]
fn tests_that_pass_on_base_are_refused_with_next_action() {
    if fixture::isolated("retroactive_steps::tests_that_pass_on_base_are_refused_with_next_action")
    {
        return;
    }
    for label in [
        "passes on base",
        "repair missing",
        "repair red at head",
        "repair red unnamed",
    ] {
        let run = match label {
            "passes on base" => Run::open(true, false, true, false),
            _ => Run::open_untested(true),
        };
        match label {
            "repair red at head" => {
                run.repo.commit(
                    "tests/repair.rs",
                    "#[test]\nfn repair() { assert_eq!(synthetic_answer::answer(), 99); }\n",
                );
            }
            "repair red unnamed" => {
                run.repo.commit("tests/repair.rs", "not valid rust\n");
            }
            _ => {}
        }
        let reply = run.call(&["done"]);
        match label {
            "passes on base" => {
                assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
                assert!(
                    reply["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("The tests pass on the base, so they prove nothing."),
                    "{reply}"
                );
                assert!(
                    reply["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("Run A result: exit code 0. Changed tests:"),
                    "{reply}"
                );
                assert!(
                    reply["refusal"]["next"]
                        .as_str()
                        .unwrap()
                        .contains("fails without the change"),
                    "{reply}"
                );
                let packet = run.call(&["next"]);
                assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
                let brief = packet["dispatch"]["brief"].as_str().unwrap_or_default();
                for part in [
                    "Strengthen the existing test in place",
                    "add a test",
                    "`Done when` line",
                    "Never delete or skip a test",
                ] {
                    assert!(brief.contains(part), "{part}: {packet}");
                }
                assert_eq!(run.state()["flail"]["base-proof"], 1, "{reply}");
                // Strengthening the existing test makes the next try prove.
                run.repo.commit(
                    "tests/expected.rs",
                    "// Done when 1\n#[test]\nfn expected() { assert_eq!(synthetic_answer::answer(), 42); }\n",
                );
                let proved = run.call(&["done"]);
                assert_eq!(proved["step"], "build", "{proved}");
                let proof = run.evidence("base-proof", "base-proof");
                assert_eq!(proof["runA"], 0, "{proof}");
                assert!(proof["runB"].is_number(), "{proof}");
                assert_ne!(proof["runB"], 0, "{proof}");
                let file = proof["baseResults"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|entry| entry["path"] == "tests/expected.rs")
                    .unwrap();
                assert_eq!(file["doneWhen"], json!([1]), "{proof}");
            }
            "repair missing" => {
                assert_eq!(
                    reply["refusal"]["code"], "base-proof-repair-missing",
                    "{reply}"
                );
                assert!(
                    reply["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("tests/repair.rs"),
                    "{reply}"
                );
                assert_eq!(
                    reply["refusal"]["next"],
                    "Write and commit the planned repair tests, then call done."
                );
            }
            "repair red at head" => {
                assert_eq!(reply["step"], "build", "{reply}");
                let (_, names, log) =
                    adlc_packs::head_failures::summary(&run.dir()).expect("head failure record");
                assert_eq!(names, ["repair"]);
                assert!(
                    log.ends_with("output/base-proof/head-precheck.log"),
                    "{log}"
                );
                let refused = run.call(&["done"]);
                assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
                assert!(
                    refused["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("head failures of the commits"),
                    "{refused}"
                );
                run.repo
                    .commit("src/lib.rs", "pub fn answer() -> u32 { 99 }\n");
                let passed = run.call(&["done"]);
                assert!(passed["refusal"].is_null(), "{passed}");
                assert_ne!(passed["step"], "build", "{passed}");
                let state: adlc::state::RunState = serde_json::from_value(run.state()).unwrap();
                let record = adlc::run_record::build(&state);
                assert_eq!(record["headFailures"][0]["test"], "repair", "{record}");
                continue;
            }
            _ => {
                assert_eq!(
                    reply["refusal"]["code"], "base-proof-repair-red-at-head",
                    "{reply}"
                );
                assert_eq!(
                    reply["refusal"]["message"],
                    "The repair tests fail at HEAD, so they do not check what the commits do."
                );
                assert_eq!(
                    reply["refusal"]["next"],
                    "Make each repair test check the commits' behavior; base-proof writes only tests. If the commits are wrong, call done with `reason`."
                );
            }
        }
        if label != "passes on base" {
            assert_eq!(run.state()["flail"]["base-proof"], 1, "{label}");
        }
    }
}

/// A failed base test that passes alone and then passes a whole rerun keeps the base green:
/// `base-proof` passes with its `flaky-test` record, the run goes on, and no owner question
/// opens (contract §6, "`base-proof`: a red base").
#[test]
fn base_proof_records_a_flaky_base_pass_and_goes_on() {
    if fixture::isolated("retroactive_steps::base_proof_records_a_flaky_base_pass_and_goes_on") {
        return;
    }
    let run = Run::open_flaky_base();
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(reply["refusal"].is_null(), "{reply}");
    assert!(
        reply["questions"].as_array().is_none_or(Vec::is_empty),
        "{reply}"
    );
    assert!(
        reply["notice"]
            .as_str()
            .is_some_and(|notice| notice.contains("records a flaky pass")),
        "{reply}"
    );
    let statement = run
        .chain()
        .into_iter()
        .find(|statement| statement.predicate.step == "base-proof")
        .unwrap();
    assert_eq!(statement.predicate.result, adlc_evidence::StepResult::Pass);
    assert!(
        statement
            .predicate
            .evidence
            .iter()
            .any(|entry| entry.name == adlc_evidence::FLAKY_EVIDENCE),
        "{statement:?}"
    );
    let flaky = run.evidence("base-proof", adlc_evidence::FLAKY_EVIDENCE);
    assert_eq!(flaky["schema"], adlc_evidence::FLAKY_SCHEMA);
    assert_eq!(flaky["step"], "base-proof");
    let [rerun] = flaky["reruns"].as_array().unwrap().as_slice() else {
        panic!("one flaky command: {flaky}");
    };
    assert_eq!(rerun["failed"], json!(["flaky_once"]));
    assert_eq!(rerun["exit"], 101);
    assert!(
        rerun["rerun"]
            .as_str()
            .is_some_and(|command| command.contains("--exact flaky_once")),
        "{rerun}"
    );
    let proof = run.evidence("base-proof", "base-proof");
    assert_eq!(proof["kind"], "test-report", "{proof}");
    assert_eq!(proof["runA"], 0);
    assert_ne!(proof["runB"], 0);
    let state: adlc::state::RunState = serde_json::from_value(run.state()).unwrap();
    let record = adlc::run_record::build(&state);
    let flaky = record["flakyTests"].as_array().cloned().unwrap_or_default();
    assert_eq!(flaky.len(), 1, "{record}");
    assert_eq!(flaky[0]["step"], "base-proof", "{record}");
    assert_eq!(flaky[0]["failed"], json!(["flaky_once"]), "{record}");
}

#[test]
fn red_base_is_refused_not_counted_as_proof() {
    if fixture::isolated("retroactive_steps::red_base_is_refused_not_counted_as_proof") {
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
    assert!(run.chain().iter().all(|s| s.predicate.step != "base-proof"));
}

#[test]
fn approved_config_only_retroactive_reaches_build_without_test_proof() {
    if fixture::isolated(
        "retroactive_steps::approved_config_only_retroactive_reaches_build_without_test_proof",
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

#[test]
fn approved_preserved_behaviour_retroactive_records_run_a_proof() {
    if fixture::isolated(
        "retroactive_steps::approved_preserved_behaviour_retroactive_records_run_a_proof",
    ) {
        return;
    }
    let run = Run::open_refactor(true);
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(
        reply["questions"].as_array().is_none_or(Vec::is_empty),
        "{reply}"
    );
    let proof = run.evidence("base-proof", "base-proof");
    assert_eq!(proof["kind"], "preserved-behaviour", "{proof}");
    assert_eq!(proof["runA"], 0, "{proof}");
    assert!(
        proof["runB"].is_null() && proof["runC"].is_null(),
        "{proof}"
    );
    assert!(proof["command"].is_string(), "{proof}");
    assert!(!run.dir().join("output/base-proof/run-b.log").exists());
    let built = run.call(&["done"]);
    assert_eq!(built["step"], "static-checks", "{built}");
    let checked = run.call(&["done"]);
    assert_eq!(checked["step"], "mutation", "{checked}");
    let unapproved = Run::open_refactor(false);
    let reply = unapproved.call(&["done"]);
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert!(
        unapproved
            .chain()
            .iter()
            .all(|s| s.predicate.step != "base-proof")
    );
    // A branch that updates an existing test contradicts the plan's `- No new test:` line.
    // ADLC ignores the line, flags it, and continues on the normal proof route.
    let updating = Run::open_refactor_updating_test(true);
    let ignored = std::fs::read_to_string(
        updating
            .repo
            .0
            .join(".git/adlc-next/runs")
            .join(&updating.id)
            .join("ignored-prose.json"),
    )
    .unwrap();
    assert!(
        ignored.contains("No new test")
            && ignored.contains("the change updates existing tests, so tests are still required"),
        "{ignored}"
    );
    let reply = updating.call(&["done"]);
    assert_eq!(reply["step"], "build", "{reply}");
    let proof = updating.evidence("base-proof", "base-proof");
    assert_ne!(proof["kind"], "preserved-behaviour", "{proof}");
    let pending = Run::open_refactor_updating_test(false);
    let packet = pending.call(&["done"]);
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert!(
        packet["questions"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("Ignored in the plan")),
        "{packet}"
    );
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
        "retroactive_steps::legacy_base_proof_survives_missing_raw_evidence_when_freeze_is_independently_verified",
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
fn missing_raw_evidence_never_waives_tests() {
    if fixture::isolated("retroactive_steps::missing_raw_evidence_never_waives_tests") {
        return;
    }
    let config = Run::open_config_only(true);
    config.prove();
    remove_raw_evidence(&config);
    let reply = config.call(&["done"]);
    assert!(reply["refusal"].is_object(), "{reply}");
    assert!(config.chain().iter().all(|s| s.predicate.step != "build"));
}

#[test]
fn config_only_proof_rechecks_approval_and_history_after_freeze() {
    if fixture::isolated(
        "retroactive_steps::config_only_proof_rechecks_approval_and_history_after_freeze",
    ) {
        return;
    }
    let stale = Run::open_config_only(true);
    assert_eq!(stale.call(&["done"])["step"], "build");
    let path = format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&stale.id, None)
    );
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
        "retroactive_steps::config_only_proof_requires_current_person_approval_and_no_mixed_work",
    ) {
        return;
    }
    let unapproved = Run::open_config_only(false);
    let reply = unapproved.call(&["done"]);
    assert_ne!(reply["step"], "build", "{reply}");
    assert!(
        unapproved
            .chain()
            .iter()
            .all(|s| s.predicate.step != "base-proof")
    );

    let stale = Run::open_config_only(true);
    let path = format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&stale.id, None)
    );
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
        assert!(
            restored
                .chain()
                .iter()
                .all(|s| s.predicate.step != "base-proof")
        );
    }
}

#[test]
fn no_tests_required_base_proof_runs_no_test() {
    if fixture::isolated("retroactive_steps::no_tests_required_base_proof_runs_no_test") {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.prove();
    let proof = run.evidence("base-proof", "base-proof");
    assert_eq!(proof["kind"], "no-tests-required");
    assert!(proof["runA"].is_null());
    assert!(proof["runB"].is_null());
    assert!(proof["runC"].is_null());
    assert!(!run.dir().join("output/base-proof/run-a.log").exists());
    assert!(
        !run.ticket()["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("mutation"))
    );
}

#[test]
fn build_after_base_proof_lets_the_builder_fix_a_proved_test() {
    if fixture::isolated(
        "retroactive_steps::build_after_base_proof_lets_the_builder_fix_a_proved_test",
    ) {
        return;
    }
    let mut run = Run::open(true, false, false, false);
    // The one real-cargo path for a retroactive base proof.
    run.real_cargo = true;
    run.prove();
    run.repo.commit(
        "tests/expected.rs",
        &existing_steps::TEST.replace("fn expected()", "fn answer_is_forty_two()"),
    );
    run.repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 1 }\n");
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let reply = run.call(&["next"]);
    assert_eq!(reply["dispatch"]["role"], "builder", "{reply}");
    run.repo
        .commit("src/lib.rs", "pub fn answer() -> u32 { 42 }\n");
    assert_eq!(run.call(&["done"])["step"], "static-checks");

    // An untouched test that passes on the run base asks no owner on an unchanged tree, and
    // the packet dispatches the builder with the proof.
    let run = Run::open_broken_legacy();
    run.prove();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("The base verdict is `passes-on-base`")
            && message.contains("this change can cause them"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap_or_default()
            .contains("Fix the change, not the test"),
        "{reply}"
    );
    let state = run.state();
    assert!(
        state["questions"].as_array().is_none_or(Vec::is_empty),
        "{state}"
    );
    let packet = run.call(&["next"]);
    assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
    assert!(packet["questions"].is_null(), "{packet}");
    let again = run.call(&["done"]);
    assert_eq!(again["refusal"]["code"], "not-ready", "{again}");
    let message = again["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("The base verdict is `passes-on-base`")
            && again["refusal"]["next"]
                .as_str()
                .unwrap_or_default()
                .contains("Fix the change, not the test"),
        "{again}"
    );
    let state = run.state();
    assert!(
        state["questions"].as_array().is_none_or(Vec::is_empty),
        "{state}"
    );
    run.repo.commit(
        "src/lib.rs",
        "pub fn answer() -> u32 { 42 }\npub fn legacy() -> u32 { 0 }\n",
    );
    assert_eq!(run.call(&["done"])["step"], "static-checks");
}

#[test]
fn base_proof_statement_has_base_proof_evidence_and_retroactive_evidence() {
    if fixture::isolated(
        "retroactive_steps::base_proof_statement_has_base_proof_evidence_and_retroactive_evidence",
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
    let mut expected = run.ticket()["retroactive"].clone();
    expected["schema"] = json!("adlc.retroactive/1");
    assert_eq!(run.evidence("base-proof", "retroactive"), expected);
    assert!(!expected.to_string().contains("description"));
}

#[test]
fn certificate_carries_retroactive_evidence_and_signal() {
    if fixture::isolated("retroactive_steps::certificate_carries_retroactive_evidence_and_signal") {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.finish(false);
    assert_eq!(
        run.evidence("certificate", "retroactive"),
        run.evidence("base-proof", "retroactive")
    );
    assert!(
        run.chain()
            .iter()
            .all(|s| s.predicate.signals.contains(&"retroactive".into()))
    );
}

#[test]
fn certificate_records_owner_kind_and_no_test_first() {
    if fixture::isolated("retroactive_steps::certificate_records_owner_kind_and_no_test_first") {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.finish(false);
    assert_eq!(
        run.evidence("certificate", "retroactive")["owner"]["kind"],
        "runner"
    );
    assert!(run.chain().iter().all(|s| s.predicate.step != "test-first"));
}

#[test]
fn retroactive_signal_cannot_be_dropped_from_state_to_get_test_first() {
    if fixture::isolated(
        "retroactive_steps::retroactive_signal_cannot_be_dropped_from_state_to_get_test_first",
    ) {
        return;
    }
    let run = Run::open(true, false, false, false);
    run.prove();
    let mut state = run.state();
    state.as_object_mut().unwrap().remove("retroactive");
    std::fs::write(run.dir().join("state.json"), state.to_string()).unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "signals-state", "{reply}");
    assert!(run.chain().iter().all(|s| s.predicate.step != "test-first"));
    assert_eq!(git(&run.repo.0, &["status", "--porcelain"]), "");
}

#[test]
fn missing_base_proof_statement_cannot_use_the_freeze_cache_for_build() {
    if fixture::isolated(
        "retroactive_steps::missing_base_proof_statement_cannot_use_the_freeze_cache_for_build",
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
fn deleting_the_ticket_seal_after_base_proof_is_refused() {
    if fixture::isolated("retroactive_steps::deleting_the_ticket_seal_after_base_proof_is_refused")
    {
        return;
    }
    let run = Run::open(false, false, false, false);
    run.prove();
    std::fs::remove_file(run.dir().join("ticket-seal.json")).unwrap();
    let reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(reply["refusal"].to_string().contains("ticket"), "{reply}");
    assert!(run.chain().iter().all(|s| s.predicate.step != "build"));
}

struct YesStop;
impl adlc::stop::Confirm for YesStop {
    fn confirm(&mut self, _: &str) -> bool {
        true
    }
}

/// Saves `run` as a core before the retroactive rename would have: the run files named in
/// `files` keep `existingWork` and the `existing-work` signal. Committed bytes, the seal and
/// the evidence stay as the current core wrote them.
fn save_with_old_names(run: &Run, files: &[&str]) {
    fn rename_signals(value: &mut Value) {
        for signal in value["signals"].as_array_mut().into_iter().flatten() {
            if signal["id"] == "retroactive" {
                signal["id"] = json!("existing-work");
            }
        }
    }
    fn rename_key(value: &mut Value) {
        let object = value.as_object_mut().unwrap();
        let work = object.remove("retroactive").unwrap();
        object.insert("existingWork".into(), work);
    }
    let signals_path = run.dir().join("signals.json");
    if files.contains(&"signals.json") {
        let mut signals: Value =
            serde_json::from_slice(&std::fs::read(&signals_path).unwrap()).unwrap();
        rename_signals(&mut signals);
        std::fs::write(&signals_path, serde_json::to_vec_pretty(&signals).unwrap()).unwrap();
    }
    let mut state = run.state();
    if files.contains(&"state.json") {
        rename_key(&mut state);
    }
    // The older core saved the digest of the signals that it wrote.
    let digest = adlc_evidence::lower_hex(&<sha2::Sha256 as sha2::Digest>::digest(
        std::fs::read(&signals_path).unwrap(),
    ));
    state["signals_sha256"] = json!(digest);
    std::fs::write(run.dir().join("state.json"), state.to_string()).unwrap();
    if files.contains(&"ticket.json") {
        let path = run.repo.0.join(format!(
            ".adlc/changes/{}/ticket.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ));
        let mut ticket = run.ticket();
        rename_key(&mut ticket);
        rename_signals(&mut ticket);
        std::fs::write(&path, serde_json::to_vec_pretty(&ticket).unwrap()).unwrap();
        git(&run.repo.0, &["add", "-f", "--", path.to_str().unwrap()]);
        git(
            &run.repo.0,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "Older ticket"],
        );
    }
}

/// A run that a core saved before the retroactive rename refuses `run-saved-names` and
/// changes no file, whichever of its files keeps an old name. The owner can still stop it.
#[test]
fn a_run_saved_before_the_retroactive_rename_refuses_and_changes_nothing() {
    if fixture::isolated(
        "retroactive_steps::a_run_saved_before_the_retroactive_rename_refuses_and_changes_nothing",
    ) {
        return;
    }
    let cases: [(&[&str], &[&str]); 4] = [
        (
            &["state.json", "signals.json", "ticket.json"],
            &[
                "state.json `existingWork`",
                "signals.json `existing-work`",
                "ticket.json `existingWork`",
                "ticket.json `existing-work`",
            ],
        ),
        (&["state.json"], &["state.json `existingWork`"]),
        (&["signals.json"], &["signals.json `existing-work`"]),
        (
            &["ticket.json"],
            &["ticket.json `existingWork`", "ticket.json `existing-work`"],
        ),
    ];
    for (files, names) in cases {
        let run = Run::open(true, false, false, false);
        save_with_old_names(&run, files);
        let snapshot = || {
            (
                std::fs::read(run.dir().join("state.json")).unwrap(),
                std::fs::read(run.dir().join("signals.json")).unwrap(),
                git(&run.repo.0, &["rev-parse", "HEAD"]),
                git(&run.repo.0, &["status", "--porcelain"]),
                run.chain().len(),
            )
        };
        let before = snapshot();
        for verb in ["next", "done"] {
            let reply = run.call(&[verb]);
            assert_eq!(
                reply["refusal"]["code"], "run-saved-names",
                "{files:?} {verb}: {reply}"
            );
            let message = reply["refusal"]["message"].as_str().unwrap();
            for name in names {
                assert!(message.contains(name), "{files:?} {name}: {reply}");
            }
            assert!(
                message.contains("was saved by adlc-next "),
                "{files:?}: {reply}"
            );
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains("kind `stop`"),
                "{reply}"
            );
            assert!(!reply.to_string().contains(".git/"), "{reply}");
        }
        assert!(before == snapshot(), "{files:?}");
        let repo = adlc::git::discover(&run.repo.0).unwrap();
        adlc::stop::stop(&repo, Some(&run.id), &mut YesStop).unwrap();
        assert_eq!(run.state()["status"], "stopped", "{files:?}");
        assert_eq!(run.chain().len(), before.4, "{files:?}");
    }
}

/// A current-format run reports why its ticket is unreadable, apart from a disagreement.
#[test]
fn an_unreadable_ticket_names_its_cause_apart_from_a_disagreement() {
    if fixture::isolated(
        "retroactive_steps::an_unreadable_ticket_names_its_cause_apart_from_a_disagreement",
    ) {
        return;
    }
    let path = |run: &Run| {
        run.repo.0.join(format!(
            ".adlc/changes/{}/ticket.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ))
    };
    type Change = fn(&mut Value);
    let cases: [(Change, &str); 2] = [
        (
            |ticket| {
                ticket["unexpected"] = json!(true);
            },
            "Cannot read the ticket's retroactive record: ticket.json is unreadable or invalid. /",
        ),
        (
            |ticket| {
                ticket["retroactive"]["commitCount"] = json!(99);
            },
            "The retroactive record differs between state.json and ticket.json.",
        ),
    ];
    for (change, message) in cases {
        let run = Run::open(true, false, false, false);
        let mut ticket = run.ticket();
        change(&mut ticket);
        std::fs::write(path(&run), serde_json::to_vec_pretty(&ticket).unwrap()).unwrap();
        let state = std::fs::read(run.dir().join("state.json")).unwrap();
        let reply = run.call(&["next"]);
        assert_eq!(reply["refusal"]["code"], "signals-state", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .starts_with(message),
            "{reply}"
        );
        assert_eq!(std::fs::read(run.dir().join("state.json")).unwrap(), state);
    }
}

/// At `base-proof`, `done` with an uncommitted test refuses before it counts a try. After the
/// spent reminders, the handover shows that refusal, not a claim that done was never called.
/// After the owner commits the test and replies `retry`, the step goes on.
#[test]
fn base_proof_handover_shows_the_uncommitted_refusal() {
    if fixture::isolated("retroactive_steps::base_proof_handover_shows_the_uncommitted_refusal") {
        return;
    }
    let run = Run::open(true, false, false, false);
    std::fs::write(
        run.repo.0.join("tests/extra.rs"),
        "#[test]\nfn extra() { assert_eq!(synthetic_answer::answer(), 42); }\n",
    )
    .unwrap();
    for _ in 0..2 {
        let reply = run.call(&["done"]);
        assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    }
    for _ in 0..3 {
        let reply = run.call(&["turn-ended"]);
        assert!(reply["nudge"].to_string().contains("base-proof"), "{reply}");
    }
    let reply = run.call(&["turn-ended"]);
    let nudge = reply["nudge"].as_str().unwrap_or_default();
    assert!(
        nudge.contains("ADLC gave the agent 3 more reminders"),
        "{reply}"
    );
    assert!(nudge.contains("tests/extra.rs"), "{reply}");
    assert!(!nudge.contains("without calling done"), "{reply}");
    let state = run.state();
    assert!(
        state["questions"].as_array().is_none_or(Vec::is_empty),
        "{state}"
    );
    assert!(state["flail"].get("base-proof").is_none(), "{state}");
    git(&run.repo.0, &["add", "--", "tests/extra.rs"]);
    git(
        &run.repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Extra test"],
    );
    run.prove();
}

#[test]
fn a_branch_test_gutted_after_the_recorded_head_lists_its_blob_in_the_run_report() {
    if fixture::isolated(
        "retroactive_steps::a_branch_test_gutted_after_the_recorded_head_lists_its_blob_in_the_run_report",
    ) {
        return;
    }
    let mut run = Run::open(true, false, false, false);
    let recorded = run.state()["retroactive"]["head"]
        .as_str()
        .unwrap()
        .to_owned();
    let blob = git(
        &run.repo.0,
        &["rev-parse", &format!("{recorded}:tests/expected.rs")],
    );
    let proved = run.prove();
    assert_eq!(proved["step"], "build", "{proved}");
    run.repo
        .commit("tests/expected.rs", "#[test]\nfn expected() {}\n");
    let reply = run.call(&["done"]);
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let saved: Value =
        serde_json::from_slice(&std::fs::read(run.dir().join("signals.json")).unwrap()).unwrap();
    assert!(
        saved["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["id"] == "existing-test-change"),
        "{saved}"
    );
    run.tail = true;
    let mut reply = run.call(&["done"]);
    assert_eq!(reply["step"], "mutation", "{reply}");
    reply = run.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let report: Value =
        serde_json::from_slice(&std::fs::read(run.dir().join("mutation/result.json")).unwrap())
            .unwrap();
    let explanations: Vec<Value> = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|mutant| mutant["outcome"] == "survived")
        .map(|mutant| json!({"mutant":mutant["id"],"reason":"The branch test now covers no assertion."}))
        .collect();
    assert!(!explanations.is_empty(), "{report}");
    run.repo.commit(
        &format!(
            ".adlc/changes/{}/mutation.json",
            adlc_evidence::run_folder::name(&run.id, None)
        ),
        &json!({"schema":"adlc.mutation-notes/1","explanations":explanations}).to_string(),
    );
    reply = run.call(&["done"]);
    assert_eq!(reply["step"], "review", "{reply}");
    reply = run.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    run.pull_request();
    let body = std::fs::read_to_string(run.dir().join("pull-request-body.md")).unwrap();
    assert!(
        !body.contains(&blob) && !body.contains("changed branch test"),
        "the pull request body leaves out the changed branch test: {body}"
    );
    let page = run.dir().join("artifacts/adlc-run-report.html");
    if !page.is_file() {
        let output = support::command()
            .current_dir(&run.repo.0)
            .args(["artifacts", "--run", &run.id])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "artifacts: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let page = std::fs::read_to_string(&page).unwrap();
    assert!(
        page.contains("tests/expected.rs") && page.contains(&blob),
        "the run report lists the changed branch test with its blob at the recorded head: {page}"
    );
    assert!(
        run.chain().iter().any(|statement| {
            statement.predicate.step == "review"
                && statement
                    .predicate
                    .reviewers
                    .iter()
                    .any(|reviewer| reviewer.id == "tests")
        }),
        "the tests reviewer reads the change"
    );
}
