use crate::scenario::Scenario;
use crate::support;
use adlc::{
    engine::FLAIL_LIMIT,
    steps::{CheckCtx, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use support::model::assert_refusal;
fn building(label: &str) -> Scenario {
    building_with_files(label, &[])
}
fn building_with_files(label: &str, files: &[(&str, &str)]) -> Scenario {
    let mut s = Scenario::with_files(label, true, "", files);
    std::fs::write(s.top.join("tests/free.rs"),"use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert!(shipping_fee(0, false) < 100);\n}\n").unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    assert_eq!(s.done()["step"], "build");
    s
}
fn prepared(label: &str) -> Scenario {
    prepared_with_files(label, &[])
}
fn prepared_with_files(label: &str, files: &[(&str, &str)]) -> Scenario {
    let mut s = building_with_files(label, files);
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    s
}

fn synthetic_mutation_check(ctx: &CheckCtx) -> Outcome {
    use adlc_evidence::{
        MUTATION_TOOL_ERROR_REASON, MUTATION_TOOL_ERROR_SCHEMA, MutationToolError,
        MutationToolErrorKind, MutationToolErrorStage,
    };

    if !ctx.on_done {
        return Outcome::Continue;
    }
    let case = std::fs::read_to_string(ctx.state_dir.join("synthetic-mutation-case")).unwrap();
    match case.as_str() {
        "test failure" | "lint failure" | "surviving mutant" => Outcome::NotReady {
            message: case,
            next: "Fix the failure, then call done.".into(),
        },
        _ => Outcome::MutationToolError(MutationToolError {
            schema: MUTATION_TOOL_ERROR_SCHEMA.into(),
            kind: MutationToolErrorKind::BuiltinMutatorInit,
            stage: if case == "pack asset" {
                MutationToolErrorStage::PackAsset
            } else {
                MutationToolErrorStage::MutatorLoad
            },
            pack: if case == "unknown pack" {
                "unknown"
            } else {
                "rust"
            }
            .into(),
            attempts: 2,
            reason: MUTATION_TOOL_ERROR_REASON.into(),
            tree: if case == "stale tree" {
                "0".repeat(40)
            } else {
                support::git(ctx.top, &["rev-parse", "HEAD^{tree}"])
            },
            restoration_verified: case != "restoration not verified",
            prior_completed: 1,
            prior_pending: 2,
        }),
    }
}

fn flip_tests_required(s: &Scenario) -> (std::path::PathBuf, Vec<u8>) {
    let path = s.top.join(format!(
        ".adlc/changes/{}/ticket.json",
        adlc_evidence::run_folder::name(&s.run, None)
    ));
    let original = std::fs::read(&path).unwrap();
    let mut ticket: Value = serde_json::from_slice(&original).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Attempted late skip"});
    std::fs::write(&path, ticket.to_string()).unwrap();
    (path, original)
}

fn assert_ticket_frozen(reply: &Value, run: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    assert_refusal(reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!(".adlc/changes/{run_folder}/ticket.json")),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Restore"),
        "{reply}"
    );
}

#[test]
fn a_mutation_run_over_the_runaway_limit_asks_the_owner_without_a_try() {
    // Each row: the owner's answer, whether it saves the accepted estimate, and whether
    // invalid mutation notes must still leave the fixed table's pause available.
    for (choice, accepts, invalid_notes) in [
        ("retry", true, false),
        ("continue", false, false),
        ("retry", true, true),
    ] {
        let mut s = prepared_with_files(
            &format!("mutation-runaway-handover-{choice}-{invalid_notes}"),
            &[(
                ".adlc/config.json",
                r#"{"testFirst":{"mode":"on"},"test":{"command":"cargo test --offline","selection":"configured"},"mutation":{"mode":"on","runawayMinutes":0}}"#,
            )],
        );
        if invalid_notes {
            let notes = s.top.join(format!(
                ".adlc/changes/{}/mutation.json",
                adlc_evidence::run_folder::name(&s.run, None)
            ));
            std::fs::write(notes, json!({"invalid":"synthetic"}).to_string()).unwrap();
        }
        let paused = s.done();
        assert_refusal(&paused, "not-ready");
        let status = s.ask("status", json!({}));
        assert_eq!(status["flail"]["count"], 0, "{status}");
        let packet = s.ask("next", json!({}));
        assert_eq!(packet["waitingFor"], "owner", "{packet}");
        let question = &packet["questions"][0];
        assert_eq!(question["id"], "handover-mutation", "{packet}");
        // Mutation never ends a run: the owner chooses how it goes on.
        assert_eq!(
            question["options"],
            json!(["retry", "continue"]),
            "{packet}"
        );
        let text = question["text"].as_str().unwrap();
        assert!(text.contains("saved"), "{text}");
        assert!(!text.contains("`stop`"), "{text}");

        let answer = s.ask(
            "answer",
            json!({"question":"handover-mutation","text":choice}),
        );
        assert_eq!(answer["ok"], true, "{choice}: {answer}");
        assert_eq!(answer["waitingFor"], "agent", "{choice}: {answer}");
        let recorded: Value = serde_json::from_slice(
            &std::fs::read(s.state().join("mutation/runaway-answer.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(recorded["choice"], choice, "{recorded}");
        assert_eq!(recorded["acceptedMs"].is_u64(), accepts, "{recorded}");
        let resumed = s.done();
        assert_refusal(&resumed, "not-ready");
        if invalid_notes {
            assert!(
                resumed["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("adlc.mutation-notes/1"),
                "{resumed}"
            );
            continue;
        }
        assert!(
            resumed["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("Surviving mutants"),
            "{choice}: {resumed}"
        );
        let packet = s.ask("next", json!({}));
        assert_eq!(packet["waitingFor"], "agent", "{choice}: {packet}");
        let report: Value =
            serde_json::from_slice(&std::fs::read(s.state().join("mutation/result.json")).unwrap())
                .unwrap();
        let mutants = report["mutants"].as_array().unwrap();
        assert!(!mutants.is_empty(), "{report}");
        assert!(
            mutants.iter().all(|m| m["outcome"] != "pending"),
            "{report}"
        );
    }
}

#[test]
fn invalid_notes_end_the_run_with_the_problem_after_the_automatic_retry() {
    let mut s = prepared("mutation-invalid-notes-handover");
    std::fs::write(
        s.top.join(format!(
            ".adlc/changes/{}/mutation.json",
            adlc_evidence::run_folder::name(&s.run, None)
        )),
        json!({"survivors":[{"location":"x","reason":"y"}]}).to_string(),
    )
    .unwrap();
    // The first sets of tries end in the automatic rounds, with no owner question.
    let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT;
    for _ in 0..FLAIL_LIMIT * rounds {
        assert_refusal(&s.done(), "not-ready");
    }
    assert_eq!(
        crate::support::auto_retries(&s.top, &s.run, "mutation"),
        rounds as usize
    );
    let packet = s.ask("next", json!({}));
    assert_eq!(packet["waitingFor"], "agent", "{packet}");
    assert_eq!(s.ask("status", json!({}))["flail"]["count"], 0);
    // The second set ends the run with no question (contract §7.2, "Rules for `done`: an
    // unresolved end").
    for count in 1..=FLAIL_LIMIT {
        let reply = s.done();
        assert_refusal(&reply, "not-ready");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(!next.contains("answer handover-"), "{reply}");
        let status = s.ask("status", json!({}));
        if count < FLAIL_LIMIT {
            assert_eq!(status["flail"]["count"], count, "{status}");
            let packet = s.ask("next", json!({}));
            assert_eq!(packet["waitingFor"], "agent", "{packet}");
            assert!(packet["questions"].is_null(), "{packet}");
            continue;
        }
        assert_eq!(
            reply["refusal"]["message"], "mutation.json needs schema adlc.mutation-notes/1.",
            "{reply}"
        );
        assert_eq!(status["status"], "stopped", "{status}");
        assert_eq!(status["stopped"]["by"], "core", "{status}");
        // The owner's report holds the problem, not the agent's fix, and offers no choice.
        let report = status["stopped"]["report"].as_str().unwrap();
        for text in [report, next] {
            assert!(text.contains("adlc.mutation-notes/1"), "{text}");
            assert!(!text.contains("{mutant, reason}"), "{text}");
        }
        assert!(!report.contains("`retry`"), "{report}");
    }
}

#[test]
fn tests_required_flip_during_build_cannot_bypass_mutation() {
    let mut s = building("mutation-ticket-build");
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    let (path, original) = flip_tests_required(&s);
    assert_ticket_frozen(&s.done(), &s.run);
    assert_eq!(s.ask("next", json!({}))["step"], "build");
    std::fs::write(path, original).unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{reply}"
    );
}

#[test]
fn tests_required_flip_during_mutation_cannot_hide_a_survivor() {
    let mut s = prepared("mutation-ticket-survivor");
    let first = s.done();
    assert_refusal(&first, "not-ready");
    assert!(
        first["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{first}"
    );
    flip_tests_required(&s);
    assert_ticket_frozen(&s.done(), &s.run);
    assert_eq!(s.ask("next", json!({}))["step"], "mutation");
}
#[test]
fn survivor_refused_blank_explanation_refused_nonblank_accepted_without_rerun() {
    let mut s = prepared("mutation-explain");
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    for part in ["adlc.mutation-notes/1", "explanations", "{mutant, reason}"] {
        assert!(
            reply["refusal"]["next"].as_str().unwrap().contains(part),
            "missing {part}: {reply}"
        );
    }
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{reply}"
    );
    let next = s.ask("next", json!({}));
    assert_eq!(next["dispatch"]["role"], "builder");
    assert_eq!(next["dispatch"]["title"], "P4 Build · Harden tests (try 2)");
    assert!(
        next["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("integer-plus-one"),
        "{next}"
    );
    let result = s.state().join("mutation/result.json");
    let report: Value = serde_json::from_slice(&std::fs::read(&result).unwrap()).unwrap();
    let survivors = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect::<Vec<_>>();
    assert!(survivors.iter().any(|m| m["rule"] == "integer-plus-one"
        && m["original"] == "0"
        && m["replacement"] == "1"));
    let notes = s.top.join(format!(
        ".adlc/changes/{}/mutation.json",
        adlc_evidence::run_folder::name(&s.run, None)
    ));
    let explanations = |reason: &str| json!({"schema":"adlc.mutation-notes/1","explanations":survivors.iter().map(|m|json!({"mutant":m["id"],"reason":reason})).collect::<Vec<_>>()});
    std::fs::write(&notes, explanations("  ").to_string()).unwrap();
    assert_refusal(&s.done(), "not-ready");
    let before: Value = serde_json::from_slice(&std::fs::read(&result).unwrap()).unwrap();
    let mut accepted = explanations("Any fee below 100 is acceptable for this synthetic case.");
    accepted["explanations"]
        .as_array_mut()
        .unwrap()
        .push(json!({"mutant":"retired-mutant","reason":"No longer generated."}));
    std::fs::write(&notes, accepted.to_string()).unwrap();
    let done = s.done();
    assert!(done["step"].is_null(), "{done}");
    assert!(done["mutationExplanations"].is_array(), "{done}");
    assert!(
        !done["instruction"]
            .as_str()
            .unwrap()
            .contains("Any fee below 100"),
        "{done}"
    );
    let mut after: Value = serde_json::from_slice(&std::fs::read(result).unwrap()).unwrap();
    assert!(after["ms"].as_u64().unwrap() >= before["ms"].as_u64().unwrap());
    after["ms"] = before["ms"].clone();
    assert_eq!(after, before, "notes alone reuse outcomes");
    let summary: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .contains("retired-mutant")
    );
    // The owner sees each explained survivor.
    let expected: Vec<Value> = survivors
        .iter()
        .map(|m| {
            json!({
                "mutant": m["id"], "path": m["file"], "line": m["line"],
                "original": m["original"], "replacement": m["replacement"],
                "reason": "Any fee below 100 is acceptable for this synthetic case.",
            })
        })
        .collect();
    assert!(!expected.is_empty());
    assert_eq!(
        s.ask("status", json!({}))["mutationExplanations"],
        json!(expected)
    );
    // Each attempt kept its line. The blank reason left the survivors unexplained, and the
    // accepted reason recorded them as explained.
    let telemetry = s.ask("status", json!({}))["mutationTelemetry"].clone();
    assert_eq!(telemetry["attempts"], 3, "{telemetry}");
    assert_eq!(
        telemetry["transitions"]["survived"],
        survivors.len(),
        "{telemetry}"
    );
    assert_eq!(
        telemetry["transitions"]["explained"],
        survivors.len(),
        "{telemetry}"
    );
}
#[test]
fn new_exact_test_kills_survivors_and_is_frozen() {
    let mut s = prepared("mutation-strengthen");
    assert_refusal(&s.done(), "not-ready");
    let file = s.top.join("tests/free_exact.rs");
    std::fs::write(&file,"use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_exactly_free() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n").unwrap();
    let done = s.done();
    assert!(done["step"].is_null(), "{done}");
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/result.json")).unwrap())
            .unwrap();
    assert!(
        report["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] != "survived")
    );
    // Both attempts keep their stage times and outcome counts, and the killed survivors
    // are recorded as test-added. The file holds no source text.
    let text = std::fs::read_to_string(s.state().join("mutation/telemetry.jsonl")).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0]["outcomes"]["survived"].as_u64().unwrap() > 0,
        "{text}"
    );
    assert_eq!(lines[1]["outcomes"]["survived"], 0, "{text}");
    for line in &lines {
        assert!(line["stages"]["callMs"].is_u64(), "{text}");
        assert!(line["stages"]["keyMs"].is_u64(), "{text}");
    }
    assert_eq!(
        lines[1]["transitions"]["test-added"],
        lines[0]["survivors"].as_array().unwrap().len(),
        "{text}"
    );
    assert!(
        !text.contains("shipping") && !text.contains("src/lib.rs"),
        "{text}"
    );
    let telemetry = s.ask("status", json!({}))["mutationTelemetry"].clone();
    assert_eq!(telemetry["attempts"], 2, "{telemetry}");
}
#[test]
fn implementation_edit_is_refused() {
    let mut s = prepared("mutation-no-code-edits");
    let file = s.top.join("src/lib.rs");
    let mut source = std::fs::read_to_string(&file).unwrap();
    source.push_str("// changed\n");
    std::fs::write(file, source).unwrap();
    let reply = s.done();
    assert_refusal(&reply, "not-ready");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Restore the implementation"),
        "{reply}"
    );
}

#[test]
fn mutation_reports_status_totals_and_carries_only_kills() {
    let mut s = prepared("mutation-totals");
    assert_refusal(&s.done(), "not-ready");
    let path = s.state().join("mutation/result.json");
    let mut before: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mutants = before["mutants"].as_array_mut().unwrap();
    assert!(mutants.iter().any(|m| m["outcome"] == "survived"));
    assert!(
        mutants
            .iter()
            .all(|mutant| mutant["command"] == "cargo test --offline"
                && mutant["tests"] == "selected")
    );
    // Leave a survivor in the cache and model a separate mutant cut by the
    // deadline, so both must run again on the new key.
    mutants
        .iter_mut()
        .find(|m| m["outcome"] == "killed")
        .unwrap()["outcome"] = json!("pending");
    let killed = before["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "killed")
        .cloned()
        .collect::<Vec<_>>();
    assert!(!killed.is_empty());
    assert_eq!(before["relatedBaselines"], json!({}));
    before["ms"] = json!(100_000);
    std::fs::write(&path, before.to_string()).unwrap();
    std::fs::write(s.top.join("tests/free_exact.rs"), "use shipping::shipping_fee;\n\n#[test]\nfn exact() {\n    assert_eq!(shipping_fee(0, false), 0);\n}\n").unwrap();
    let done = s.done();
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    let after: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let status = s.ask("status", json!({}));
    let totals = &status["mutation"];
    let mutants = after["mutants"].as_array().unwrap();
    assert_eq!(totals["selected"], mutants.len(), "{status}");
    assert_eq!(totals["carriedOver"], killed.len());
    assert_eq!(totals["run"], mutants.len() - killed.len());
    assert_eq!(totals["skipped"]["test file"], 2);
    assert!(totals["ms"].as_u64().unwrap() >= 100_000);
    assert_eq!(totals["ms"], after["ms"]);
    assert_eq!(totals["classicReasons"], after["classicReasons"]);
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed");
        if let Some(old) = killed.iter().find(|m| m["id"] == mutant["id"]) {
            assert_eq!(mutant["carried"], true);
            assert_eq!(mutant["ms"], old["ms"]);
            assert_eq!(mutant["command"], old["command"]);
            assert_eq!(mutant.get("classicReason"), old.get("classicReason"));
        } else {
            assert_ne!(mutant["carried"], true);
            assert_eq!(mutant["command"], "cargo test --offline");
            assert_eq!(mutant["tests"], "selected");
        }
    }
    assert!(after["skipped"].as_array().unwrap().contains(&json!({
        "file":"tests/free_exact.rs","reason":"test file"
    })));
    let summary: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .contains("carried over")
    );
}

#[test]
fn files_the_base_marks_generated_are_not_mutated() {
    let mut s = Scenario::with_files(
        "mutation-generated",
        true,
        "",
        &[
            (".gitattributes", "src/generated.rs linguist-generated\n"),
            ("src/generated.rs", "pub fn table() -> u8 {\n    1\n}\n"),
        ],
    );
    std::fs::write(s.top.join("tests/free.rs"),"use shipping::shipping_fee;\n\n#[test]\nfn zero_weight_is_free() {\n    assert!(shipping_fee(0, false) < 100);\n}\n").unwrap();
    s.spec("cargo test --offline", &support::file_check("Cargo.toml"));
    assert_eq!(s.done()["step"], "build");
    let file = s.top.join("src/lib.rs");
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "    if weight_kg > 30 {",
        "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
    );
    std::fs::write(file, source).unwrap();
    std::fs::write(
        s.top.join("src/generated.rs"),
        "pub fn table() -> u8 {\n    2\n}\n",
    )
    .unwrap();
    assert_eq!(s.done()["step"], "static-checks");
    assert_eq!(s.done()["step"], "mutation");
    s.done();
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/result.json")).unwrap())
            .unwrap();
    assert!(
        report["skipped"]
            .as_array()
            .unwrap()
            .contains(&json!({"file":"src/generated.rs","reason":"generated"})),
        "{report}"
    );
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty(), "{report}");
    assert!(
        mutants.iter().all(|m| m["file"] != "src/generated.rs"),
        "{report}"
    );
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Model a process killed mid-mutant: `src/lib.rs` holds `current`, and the journal records
/// the committed original and `mutant`. Returns the original bytes.
fn killed_mid_mutant(s: &Scenario, mutant: &[u8], current: &[u8]) -> Vec<u8> {
    let file = s.top.join("src/lib.rs");
    let original = std::fs::read(&file).unwrap();
    let state = s.state().join("mutation");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &original).unwrap();
    std::fs::write(
        state.join("restore.json"),
        json!({"file":"src/lib.rs","originalSha256":sha256(&original),"mutantSha256":sha256(mutant)})
            .to_string(),
    )
    .unwrap();
    std::fs::write(&file, current).unwrap();
    original
}

fn mutant_of(original: &[u8]) -> Vec<u8> {
    let source = String::from_utf8(original.to_vec()).unwrap();
    let mutant = source.replacen("weight_kg > 30", "weight_kg >= 30", 1);
    assert_ne!(mutant, source);
    mutant.into_bytes()
}

#[test]
fn next_names_a_leftover_mutant_and_done_restores_it_in_the_mutation_step() {
    let mut s = prepared("mutation-leftover-done-restores");
    let original = std::fs::read(s.top.join("src/lib.rs")).unwrap();
    let mutant = mutant_of(&original);
    killed_mid_mutant(&s, &mutant, &mutant);
    let packet = s.ask("next", json!({}));
    assert_eq!(packet["mutantLeftover"]["file"], "src/lib.rs", "{packet}");
    assert_eq!(packet["mutantLeftover"]["state"], "mutant", "{packet}");
    let reply = s.done();
    assert_ne!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_ne!(reply["refusal"]["code"], "mutant-leftover", "{reply}");
    assert_eq!(std::fs::read(s.top.join("src/lib.rs")).unwrap(), original);
    assert!(!s.state().join("mutation/restore.json").exists());
    assert!(!s.state().join("mutation/restore.bin").exists());
    let packet = s.ask("next", json!({}));
    assert!(packet.get("mutantLeftover").is_none(), "{packet}");
}

/// Each `mutation_off` row: the run base's config, the source that the run records, whether
/// the step runs mutants, and whether an older core started the run without a mutation mode.
/// Each run writes the preview; only `on` runs mutants. An older run gets the mode that the
/// settings give now, keeps it in run state, and tells the owner once.
#[test]
fn mutation_off_writes_the_preview_in_place_of_mutants() {
    for (name, config, source, runs, older) in [
        (
            "default",
            r#"{"testFirst":{"mode":"on"},"test":{"command":"cargo test --offline","selection":"configured"}}"#,
            "default",
            false,
            false,
        ),
        (
            "repository off",
            r#"{"testFirst":{"mode":"on"},"test":{"command":"cargo test --offline","selection":"configured"},"mutation":{"mode":"off"}}"#,
            "repository",
            false,
            false,
        ),
        (
            "repository on",
            r#"{"testFirst":{"mode":"on"},"test":{"command":"cargo test --offline","selection":"configured"},"mutation":{"mode":"on"}}"#,
            "repository",
            true,
            false,
        ),
        (
            "older core, default",
            r#"{"testFirst":{"mode":"on"},"test":{"command":"cargo test --offline","selection":"configured"}}"#,
            "default",
            false,
            true,
        ),
        (
            "older core, repository on",
            r#"{"testFirst":{"mode":"on"},"test":{"command":"cargo test --offline","selection":"configured"},"mutation":{"mode":"on"}}"#,
            "repository",
            true,
            true,
        ),
    ] {
        let mut s = prepared_with_files("mutation-off", &[(".adlc/config.json", config)]);
        let state_path = s.state().join("state.json");
        let read_state =
            || serde_json::from_slice::<Value>(&std::fs::read(&state_path).unwrap()).unwrap();
        let chosen = json!({"mode": if runs { "on" } else { "off" }, "source": source});
        let mut state = read_state();
        assert_eq!(state["mutationMode"], chosen, "{name}");
        if older {
            state.as_object_mut().unwrap().remove("mutationMode");
            std::fs::write(&state_path, state.to_string()).unwrap();
        } else {
            // With off, nothing can survive, so the step dispatches no builder.
            let packet = s.ask("next", json!({}));
            assert_eq!(packet["step"], "mutation", "{name}: {packet}");
            assert_eq!(packet["dispatch"].is_object(), runs, "{name}: {packet}");
        }
        let reply = s.done();
        assert_eq!(read_state()["mutationMode"], chosen, "{name}");
        let told = format!(
            "Mutation testing is {} for this run ({source}:",
            if runs { "on" } else { "off" }
        );
        assert_eq!(
            reply["notice"]
                .as_str()
                .is_some_and(|notice| notice.starts_with(&told)),
            older,
            "{name}: {reply}"
        );
        let preview: Value = serde_json::from_slice(
            &std::fs::read(s.state().join("mutation/preview.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(preview["schema"], "adlc.mutation-preview/1", "{name}");
        assert_eq!(preview["mode"], if runs { "on" } else { "off" }, "{name}");
        assert_eq!(preview["partial"], false, "{name}: {preview}");
        assert_eq!(preview["command"], "cargo test --offline", "{name}");
        assert!(
            preview["tree"]
                .as_str()
                .is_some_and(|tree| tree.len() == 40),
            "{name}: {preview}"
        );
        let mutants = preview["mutants"].as_array().unwrap();
        assert!(!mutants.is_empty(), "{name}: {preview}");
        assert!(
            mutants.iter().all(|m| m["file"] == "src/lib.rs"),
            "{name}: {preview}"
        );
        assert_eq!(
            preview["files"],
            json!([{"file": "src/lib.rs", "mutants": mutants.len()}]),
            "{name}"
        );
        let result = s.state().join("mutation/result.json");
        if runs {
            // The preview names the mutants that the step then runs, by their ids.
            assert_refusal(&reply, "not-ready");
            let result: Value = serde_json::from_slice(&std::fs::read(result).unwrap()).unwrap();
            let ids = |list: &Value| {
                let mut ids = list
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["id"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>();
                ids.sort();
                ids
            };
            assert_eq!(ids(&preview["mutants"]), ids(&result["mutants"]), "{name}");
        } else {
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert!(reply["step"].is_null(), "{name}: {reply}");
            assert!(reply["questions"].is_null(), "{name}: {reply}");
            let notice = reply["notice"].as_str().unwrap_or_default();
            assert!(
                notice.contains(&format!(
                    "Mutation testing did not run (off). Preview: {} mutants on 1 file",
                    mutants.len()
                )) && notice.ends_with(". The run continues without a mutation pass."),
                "{name}: {reply}"
            );
            assert_eq!(preview["source"], source, "{name}");
            assert!(!result.exists(), "{name}: no mutant ran");
        }
    }
}

#[test]
fn changed_code_without_mutants_continues_without_asking() {
    let mut s = building("mutation-no-mutants");
    let file = s.top.join("src/lib.rs");
    // The new lines change behavior but hold no operator, literal, condition or statement.
    let source = std::fs::read_to_string(&file).unwrap().replace(
        "pub fn shipping_fee(weight_kg: u32, express: bool) -> u32 {\n",
        "pub fn shipping_fee(weight_kg: u32, express: bool) -> u32 {\n    weight_kg\n        .checked_ilog2()\n        .map_or(u32::MIN, |_| paid_fee(weight_kg, express))\n}\n\nfn paid_fee(weight_kg: u32, express: bool) -> u32 {\n",
    );
    std::fs::write(file, source).unwrap();
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let reply = s.done();
    assert_eq!(reply["step"], "mutation", "{reply}");
    let reply = s.done();
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(reply["notice"].is_string(), "{reply}");
    let result: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/result.json")).unwrap())
            .unwrap();
    assert_eq!(result["noMutantLines"]["src/lib.rs"], json!([13, 14, 15]));
    let summary: Value =
        serde_json::from_slice(&std::fs::read(s.state().join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .starts_with("Mutation passed: nothing to mutate on changed lines."),
        "{summary}"
    );

    // A confirmed tool error is distinct from both a no-mutant result and a failed check.
    for (name, advances) in [
        ("pack asset", true),
        ("mutator load", true),
        ("test failure", false),
        ("lint failure", false),
        ("surviving mutant", false),
        ("stale tree", false),
        ("restoration not verified", false),
        ("unknown pack", false),
    ] {
        let repo = support::scratch_repo("synthetic-mutation-outcome");
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"}}"#,
        )
        .unwrap();
        std::fs::write(
            repo.join(".gitignore"),
            ".adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n",
        )
        .unwrap();
        support::git(&repo, &["add", "-f", ".adlc/config.json", ".gitignore"]);
        support::git(&repo, &["commit", "-qm", "Synthetic policy"]);
        let table = StepTable::new(vec![
            Step {
                id: "mutation",
                instruction: "Call done.",
                may_write: &[],
                why: "Check the mutation result.",
                check: synthetic_mutation_check,
                dispatch: None,
            },
            Step {
                id: "after",
                instruction: "Continue.",
                may_write: &[],
                why: "Check that the run advances.",
                check: |_| Outcome::Continue,
                dispatch: None,
            },
        ])
        .unwrap();
        let engine = support::held_engine(repo.path.clone(), table);
        let call = |op| {
            support::handle(
                &engine,
                &json!({"op":op,"session":"mutation-outcome","request":"Edit a synthetic note"}),
            )
        };
        let started = call("start");
        assert_eq!(started["step"], "mutation", "{name}: {started}");
        let run = started["run"].as_str().unwrap();
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::write(dir.join("synthetic-mutation-case"), name).unwrap();
        let reply = call("done");
        if advances {
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert_eq!(reply["step"], "after", "{name}: {reply}");
            assert_eq!(reply["waitingFor"], "agent", "{name}: {reply}");
            assert!(
                reply["questions"].is_null() || reply["questions"] == json!([]),
                "{name}: {reply}"
            );
            let notice = reply["notice"].as_str().unwrap().to_lowercase();
            assert!(
                notice.contains("incomplete")
                    || notice.contains("did not complete")
                    || notice.contains("not complete"),
                "{name}: {reply}"
            );
            assert!(
                !reply.to_string().to_lowercase().contains("mutation passed"),
                "{name}: {reply}"
            );
        } else {
            assert_eq!(reply["ok"], false, "{name}: {reply}");
            let next = call("next");
            assert_eq!(next["step"], "mutation", "{name}: {next}");
        }
    }
}

/// Writes `files` and commits everything as the agent does, from the repository root.
fn commit_files(top: &std::path::Path, message: &str, files: &[(String, &str)]) {
    for (path, text) in files {
        let target = top.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, text).unwrap();
    }
    for args in [
        vec!["add", "--all"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            message,
        ],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(top)
                .status()
                .unwrap()
                .success()
        );
    }
}

/// A passing `done` makes no record commit: the run files stay on the branch until the finish
/// or a stop (contract §7.2, "Folded run files"). Mutation counts a change of the agent to such a
/// file, also under a later commit of the agent, such as a test for a survivor.
#[test]
fn mutation_runs_after_a_run_file_commit_and_still_counts_the_agent() {
    // A row: what the agent commits during `mutation`, before `done`, and whether mutation
    // runs (`None`) or refuses `not-ready` with a reply that names the path (`Some`).
    type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], Option<&'a str>);
    let premortem = r#"{"risks":[{"text":"A synthetic risk."}]}"#;
    // The same file with other text: the same text would match the snapshot of `built.json`.
    let changed = r#"{"risks":[{"text":"Another synthetic risk."}]}"#;
    let more_tests = "use shipping::shipping_fee;\n\n#[test]\nfn one_kg_costs() {\n    assert!(shipping_fee(1, false) > 0);\n}\n";
    let rows: &[Row] = &[
        ("the run file stays committed", &[], None),
        (
            "a test commit on top of the run file",
            &[("tests/more.rs", more_tests)],
            None,
        ),
        (
            "the agent changes the run file",
            &[("{folder}/premortem.json", changed)],
            Some("premortem.json"),
        ),
    ];
    for (at, (name, files, refused)) in rows.iter().enumerate() {
        let mut s = building(&format!("mutation-after-record-{at}"));
        let file = s.top.join("src/lib.rs");
        let source = std::fs::read_to_string(&file).unwrap().replace(
            "    if weight_kg > 30 {",
            "    if weight_kg == 0 {\n        return 0;\n    }\n    if weight_kg > 30 {",
        );
        std::fs::write(file, source).unwrap();
        assert_eq!(s.done()["step"], "static-checks", "{name}");
        let folder = format!(
            ".adlc/changes/{}",
            adlc_evidence::run_folder::name(&s.run, None)
        );
        commit_files(
            &s.top,
            "work",
            &[(format!("{folder}/premortem.json"), premortem)],
        );
        assert_eq!(s.done()["step"], "mutation", "{name}");
        // No record commit sits on the branch, and the committed run file is still in place.
        let subjects = support::git(&s.top, &["log", "--format=%s"]);
        assert!(
            !subjects
                .lines()
                .any(|subject| subject == adlc::run_record::COMMIT_MESSAGE),
            "{name}: {subjects}"
        );
        assert!(
            s.top.join(&folder).join("premortem.json").is_file(),
            "{name}"
        );
        let files: Vec<(String, &str)> = files
            .iter()
            .map(|(path, text)| (path.replace("{folder}", &folder), *text))
            .collect();
        if !files.is_empty() {
            commit_files(&s.top, "agent change", &files);
        }
        let reply = s.done();
        match refused {
            None => assert!(
                s.state().join("mutation/totals.json").is_file(),
                "{name}: mutation must run: {reply}"
            ),
            Some(path) => {
                // The agent's file counts. The record commit's own paths do not.
                assert_refusal(&reply, "not-ready");
                let text = reply.to_string();
                assert!(text.contains(path), "{name}: {text}");
                assert!(!text.contains("run-record.json"), "{name}: {text}");
            }
        }
    }
}
