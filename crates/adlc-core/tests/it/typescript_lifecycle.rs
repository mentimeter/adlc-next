use crate::support;
use serde_json::{Value, json};
use std::path::Path;
use support::model::{Call, Model, assert_refusal};

fn at_test_first(source_error: bool, pretty: bool) -> Option<(Model, String)> {
    at_test_first_with_script(source_error, pretty, None)
}

fn at_test_first_with_script(
    source_error: bool,
    pretty: bool,
    script: Option<&str>,
) -> Option<(Model, String)> {
    at_test_first_with_models(source_error, pretty, script, None)
}

fn at_test_first_with_models(
    source_error: bool,
    pretty: bool,
    script: Option<&str>,
    models: Option<&adlc_conformance::model_stub::Stub>,
) -> Option<(Model, String)> {
    if !adlc_conformance::mutator::needs_node("typescript lifecycle") {
        return None;
    }
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/typescript/test-repo");
    if !fixture.join("node_modules/typescript/bin/tsc").is_file() {
        adlc_conformance::test_env::skip(
            "typescript lifecycle",
            "the TypeScript fixture dependencies",
            "Run npm ci in conformance/packs/typescript/test-repo.",
        );
        return None;
    }
    let mut model = if let Some(models) = models {
        Model::signal_driven("typescript-lifecycle").with_env(vec![
            ("ADLC_AI_GATEWAY_URL", models.url()),
            ("AI_GATEWAY_API_KEY", ["synthetic", "key"].join("-")),
        ])
    } else {
        Model::builtin("typescript-lifecycle")
    };
    // These runs check every step, mutation included, so mutation is on.
    let mut config = json!({"signing":{"mode":"unsigned"},"test":{"command":"node --test test/new.test.ts test/hollow.test.ts"},"mutation":{"mode":"on"}});
    if models.is_some() {
        config["test"]["command"] = json!("node --test");
    }
    if pretty {
        config["staticChecks"] = json!({"typescript/typecheck":"node node_modules/typescript/bin/tsc --noEmit --pretty"});
    }
    let mut calls = vec![Call::write(".adlc/config.json", config.to_string())];
    for file in [
        ".gitignore",
        "package.json",
        "package-lock.json",
        "tsconfig.json",
        "src/shipping.ts",
        "test/hollow.test.ts",
    ] {
        let mut contents = std::fs::read_to_string(fixture.join(file))
            .unwrap()
            .replace("\r\n", "\n");
        if models.is_some() && file == ".gitignore" {
            contents.push_str("/node_modules\n");
        }
        if source_error && file == "src/shipping.ts" {
            contents.push_str("\nconst bad: number = 'x';\n");
        }
        if let (Some(script), "package.json") = (script, file) {
            let mut package: Value = serde_json::from_str(&contents).unwrap();
            package["scripts"] = json!({});
            package["scripts"][script] = json!("node scoped.mjs");
            contents = package.to_string();
        }
        calls.push(Call::write(file, contents));
    }
    if script.is_some() {
        calls.push(Call::write(
            "scoped.mjs",
            "console.log('synthetic scoped check ran');\n",
        ));
    }
    model.replay(calls);
    for args in [
        ["add", "."].as_slice(),
        ["commit", "--no-gpg-sign", "-m", "fixture"].as_slice(),
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&model.repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let tools = fixture.join("node_modules").canonicalize().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(tools, model.repo.join("node_modules")).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(model.repo.join("node_modules"))
            .arg(tools)
            .status()
            .unwrap()
            .success()
    );
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Charge freight at weight 30"}),
    ));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    // Like support::scenario, this fixed table has no live signal classifier.
    // Seed the test requirement as verified evidence, not mutable ticket data.
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &model.repo,
        ticket: &run,
        step: "test-first",
        reason: "Synthetic fixed-table fixture requires tests",
        signals: &["behavior-change".into()],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["tests"] = json!({"required":true,"skipReason":""});
    ticket["decisions"] = json!([]);
    let spec = "# Shipping\n\n## Intent\nCharge freight at weight 30.\n\n## Done when\nFreight starts at 30.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `node --test --test-name-pattern=freight test/new.test.ts`\n";
    model.replay(vec![
        Call::write(
            format!(".adlc/changes/{run_folder}/ticket.json"),
            ticket.to_string(),
        ),
        Call::write(format!(".adlc/changes/{run_folder}/spec.md"), spec),
    ]);
    let planned = model.one(Call::send("done"));
    assert_eq!(planned["step"], "questions", "{planned}");
    assert_eq!(model.one(Call::send("done"))["step"], "plan-approval");
    struct Yes;
    impl adlc_core::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    adlc_core::approve::approve(
        &adlc_core::git::discover(&model.repo).unwrap(),
        &run,
        &mut Yes,
    )
    .unwrap();
    // Without subagents the premortem records "not run" and passes in the same done.
    let opened = model.one(Call::send("done"));
    assert_eq!(opened["step"], "test-first", "{opened}");
    Some((model, run))
}

const RED_TEST: &str = "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { shippingFee } from '../src/shipping.ts';\ntest('freight at 30', () => assert.equal(shippingFee(30, false), 9900));\n";
const TYPE_ERROR: &str = "\nconst bad: number = 'x';\n";
/// The end of each static-check sentence in the fixture, which configures no formatter.
const NO_FORMATTER: &str = "typescript/biome-format does not run (the run base has no biome.json or biome.jsonc; set staticChecks typescript/biome-format in .adlc/config.json to run it); typescript/oxfmt does not run (the run base has no .oxfmtrc.json or .oxfmtrc.jsonc; set staticChecks typescript/oxfmt in .adlc/config.json to run it).";
const SCOPED_CHECK: &str = "Static checks: typescript/typecheck runs `npm run typecheck:affected` (package.json script typecheck:affected); ";
const DISPATCH_DESCRIPTION: &str = " Pass dispatch.title as the subagent tool's description.";
const PACK_FALLBACK: &str = "Static checks: typescript/typecheck falls back to `node node_modules/typescript/bin/tsc --noEmit`";

fn packet_instruction(packet: &Value) -> &str {
    assert!(packet.get("staticChecks").is_none(), "{packet}");
    assert!(packet.get("staticCheckNotes").is_none(), "{packet}");
    packet["instruction"].as_str().unwrap()
}

#[test]
fn scoped_script_absence_leaves_the_instruction_unchanged() {
    let Some((mut model, _)) = at_test_first(false, false) else {
        return;
    };
    model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
    let packet = model.one(Call::send("next"));
    assert!(
        packet_instruction(&packet).ends_with(&format!(
            "Static checks: {NO_FORMATTER}{DISPATCH_DESCRIPTION}"
        )),
        "{packet}"
    );
}

#[test]
fn scoped_script_keeps_the_base_manager_and_packet_explains_settings_drift() {
    let Some((mut model, _)) = at_test_first_with_script(false, false, Some("typecheck:affected"))
    else {
        return;
    };
    model.replay(vec![
        Call::write("test/new.test.ts", RED_TEST),
        Call::write("bun.lock", ""),
    ]);
    let packet = model.one(Call::send("next"));
    assert!(
        packet_instruction(&packet).ends_with(&format!(
            "{SCOPED_CHECK}{NO_FORMATTER}{DISPATCH_DESCRIPTION}"
        )),
        "{packet}"
    );
    model.replay(vec![Call::write(".npmrc", "fund=false\n")]);
    let fallback = model.one(Call::send("next"));
    let instruction = packet_instruction(&fallback);
    assert!(instruction.contains(PACK_FALLBACK), "{fallback}");
}

#[test]
fn scoped_script_is_in_three_step_packets() {
    for script in ["typecheck:affected", "typecheck"] {
        let Some((mut model, run)) = at_test_first_with_script(false, false, Some(script)) else {
            return;
        };
        let selected = format!(
            "Static checks: typescript/typecheck runs `npm run {script}` (package.json script {script}); {NO_FORMATTER}"
        );
        let empty = model.one(Call::send("next"));
        assert!(
            !packet_instruction(&empty).contains("Static checks:"),
            "{script}: {empty}"
        );
        model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
        let first = model.one(Call::send("next"));
        assert_eq!(first["step"], "test-first");
        assert!(
            packet_instruction(&first).ends_with(&format!("{selected}{DISPATCH_DESCRIPTION}")),
            "{script}: {first}"
        );
        let package = std::fs::read_to_string(model.repo.join("package.json")).unwrap();
        model.replay(vec![Call::write(
            "package.json",
            package.replace("node scoped.mjs", "node changed.mjs"),
        )]);
        let fallback = model.one(Call::send("next"));
        let instruction = packet_instruction(&fallback);
        assert!(instruction.contains(PACK_FALLBACK), "{script}: {fallback}");
        model.replay(vec![Call::write("package.json", package)]);
        let build = model.one(Call::send("done"));
        assert_eq!(build["step"], "build", "{script}: {build}");
        assert!(
            packet_instruction(&build).ends_with(&format!("{selected}{DISPATCH_DESCRIPTION}")),
            "{script}: {build}"
        );
        let source = std::fs::read_to_string(model.repo.join("src/shipping.ts")).unwrap();
        model.replay(vec![Call::write(
            "src/shipping.ts",
            source.replace("weightKg > 30", "weightKg >= 30"),
        )]);
        let checks = model.one(Call::send("done"));
        assert_eq!(checks["step"], "static-checks", "{script}: {checks}");
        assert!(
            packet_instruction(&checks).ends_with(&selected),
            "{script}: {checks}"
        );
        let done = model.one(Call::send("done"));
        assert_eq!(done["step"], "mutation", "{script}: {done}");
        assert!(
            !packet_instruction(&done).contains("Static checks:"),
            "{script}: {done}"
        );
        let state = model.repo.join(format!(".git/adlc-next/runs/{run}"));
        assert_eq!(
            adlc_packs::steps::replaced_checks(&state).unwrap(),
            [json!({"check":"typescript/typecheck","command":format!("npm run {script}")})],
            "{script}"
        );
    }
}

#[test]
fn static_check_config_override_is_named_in_the_instruction() {
    let Some((mut model, _)) = at_test_first_with_script(false, true, Some("typecheck:affected"))
    else {
        return;
    };
    model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
    let packet = model.one(Call::send("next"));
    assert!(
        packet_instruction(&packet).ends_with(&format!("Static checks: typescript/typecheck runs `node node_modules/typescript/bin/tsc --noEmit --pretty` (.adlc/config.json staticChecks); {NO_FORMATTER}{DISPATCH_DESCRIPTION}")),
        "{packet}"
    );
}

fn missing_export_test() -> String {
    RED_TEST.replace("shippingFee", "freightFee")
}

fn assert_static_refusal(model: &mut Model, run: &str, check: &str, diagnostic: &str) -> Value {
    let denied = model.one(Call::send("done"));
    assert_refusal(&denied, "not-ready");
    let message = denied["refusal"]["message"].as_str().unwrap();
    assert!(message.contains(check), "{denied}");
    assert!(message.contains("test/new.test.ts"), "{denied}");
    assert!(message.contains(diagnostic), "{denied}");
    let next = denied["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("commit only the test files"), "{denied}");
    let state = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    assert!(!state.join("frozen.json").exists());
    let log = std::fs::read_to_string(state.join("log.jsonl")).unwrap();
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["cause"], "static-failed", "{last}");
    denied
}

#[test]
fn test_first_refuses_a_new_test_with_a_type_error() {
    let Some((mut model, run)) = at_test_first(false, false) else {
        return;
    };
    model.replay(vec![Call::write(
        "test/new.test.ts",
        format!("{RED_TEST}{TYPE_ERROR}"),
    )]);
    assert_static_refusal(&mut model, &run, "typescript/typecheck", "TS2322");
}

#[test]
fn test_first_allows_a_missing_export() {
    let Some((mut model, _)) = at_test_first(false, false) else {
        return;
    };
    model.replay(vec![Call::write("test/new.test.ts", missing_export_test())]);
    let done = model.one(Call::send("done"));
    assert_eq!(done["step"], "build", "{done}");
}

#[test]
fn test_first_refuses_a_missing_export_from_a_non_relative_module() {
    let Some((mut model, run)) = at_test_first(false, false) else {
        return;
    };
    let test = RED_TEST.replace(
        "import test from 'node:test';",
        "import { freightFee as test } from 'node:test';",
    );
    model.replay(vec![Call::write("test/new.test.ts", test)]);
    assert_static_refusal(&mut model, &run, "typescript/typecheck", "TS2305");
}

#[test]
fn test_first_refuses_a_type_error_alongside_a_missing_export() {
    let Some((mut model, run)) = at_test_first(false, true) else {
        return;
    };
    model.replay(vec![Call::write(
        "test/new.test.ts",
        format!("{}{TYPE_ERROR}", missing_export_test()),
    )]);
    let denied = assert_static_refusal(&mut model, &run, "--pretty", "TS2322");
    assert!(
        !denied["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("TS2305"),
        "{denied}"
    );
}

#[test]
fn test_first_leaves_non_test_type_errors_to_static_checks() {
    let Some((mut model, run)) = at_test_first(true, false) else {
        return;
    };
    model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
    let done = model.one(Call::send("done"));
    assert_eq!(done["step"], "build", "{done}");
    let log = std::fs::read_to_string(model.repo.join(format!(
        ".git/adlc-next/runs/{run}/output/test-first/typescript-typecheck.log"
    )))
    .unwrap();
    assert!(
        log.contains("src/shipping.ts") && log.contains("TS2322"),
        "{log}"
    );
}

#[test]
fn test_first_refuses_a_lint_error_in_a_new_test() {
    let Some((mut model, run)) = at_test_first(false, false) else {
        return;
    };
    model.replay(vec![Call::write(
        "test/new.test.ts",
        format!("// @ts-nocheck\n{RED_TEST}"),
    )]);
    assert_static_refusal(
        &mut model,
        &run,
        "typescript/security-lint",
        "lint-off-blanket",
    );
}

#[test]
fn mutation_added_type_error_is_refused_by_final_static_checks() {
    // The replayed model reports no judge capability, so the core adds both signals.
    let models = adlc_conformance::model_stub::Stub::start(vec![]);
    let Some((mut model, run)) = at_test_first_with_models(false, false, None, Some(&models))
    else {
        return;
    };
    let commit = |repo: &Path, path: &str| {
        for args in [
            ["add", "--", path].as_slice(),
            [
                "commit",
                "--no-gpg-sign",
                "-m",
                "Synthetic change",
                "--",
                path,
            ]
            .as_slice(),
        ] {
            let output = adlc_conformance::core::isolated_command("git")
                .current_dir(repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    };
    model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
    commit(&model.repo, "test/new.test.ts");
    let packet = model.one(Call::send("done"));
    assert_eq!(packet["step"], "build", "{packet}");
    let source = std::fs::read_to_string(model.repo.join("src/shipping.ts")).unwrap();
    model.replay(vec![Call::write(
        "src/shipping.ts",
        source.replace("weightKg > 30", "weightKg >= 30"),
    )]);
    commit(&model.repo, "src/shipping.ts");
    let packet = model.one(Call::send("done"));
    assert_eq!(packet["step"], "static-checks", "{packet}");
    assert_eq!(model.one(Call::send("done"))["step"], "mutation");
    let path = "test/mutation-added.test.ts";
    model.replay(vec![Call::write(path, "const n: number = 'x';\n")]);
    let output = adlc_conformance::core::isolated_command("node")
        .current_dir(&model.repo)
        .arg("--test")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(path));
    commit(&model.repo, path);
    let denied = model.one(Call::send("done"));
    assert_refusal(&denied, "not-ready");
    let message = denied["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("typescript/typecheck")
            && message.contains("TS2322")
            && message.contains(path),
        "{denied}"
    );
    let next = model.one(Call::send("next"));
    assert_eq!(next["step"], "mutation", "{next}");
    assert_eq!(next["dispatch"]["role"], "builder", "{next}");
    assert_eq!(model.one(Call::send("status"))["flail"]["count"], 1);
    assert!(
        adlc_evidence::read_chain(&model.repo, &run)
            .unwrap()
            .iter()
            .all(|(_, bytes)| {
                let statement: adlc_evidence::Statement = serde_json::from_slice(bytes).unwrap();
                statement.predicate.step != "certificate" && statement.predicate.step != "mutation"
            })
    );
}

#[test]
fn scripted_typescript_plan_red_build_static_mutation_and_explanations() {
    let Some((mut model, run)) = at_test_first(false, false) else {
        return;
    };
    model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
    assert_eq!(model.one(Call::send("done"))["step"], "build");
    let source = std::fs::read_to_string(model.repo.join("src/shipping.ts")).unwrap();
    model.replay(vec![Call::write(
        "src/shipping.ts",
        source.replace("weightKg > 30", "weightKg >= 30"),
    )]);
    assert_eq!(model.one(Call::send("done"))["step"], "static-checks");
    assert_eq!(model.one(Call::send("done"))["step"], "mutation");
    let refused = model.one(Call::send("done"));
    assert_refusal(&refused, "not-ready");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Surviving mutants"),
        "{refused}"
    );
    let result_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/mutation/result.json"));
    let before: Value = serde_json::from_slice(&std::fs::read(&result_path).unwrap()).unwrap();
    let survivors: Vec<_> = before["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect();
    assert!(!survivors.is_empty());
    let notes = |reason: &str| json!({"schema":"adlc.mutation-notes/1","explanations":survivors.iter().map(|m|json!({"mutant":m["id"],"reason":reason})).collect::<Vec<_>>()});
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let path = format!(".adlc/changes/{run_folder}/mutation.json");
    model.replay(vec![Call::write(&path, notes(" ").to_string())]);
    assert_refusal(&model.one(Call::send("done")), "not-ready");
    model.replay(vec![Call::write(&path, notes("This synthetic scenario checks only the fee at weight 30; other boundaries are out of scope.").to_string())]);
    let done = model.one(Call::send("done"));
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    let mut after: Value = serde_json::from_slice(&std::fs::read(result_path).unwrap()).unwrap();
    assert!(after["ms"].as_u64().unwrap() >= before["ms"].as_u64().unwrap());
    after["ms"] = before["ms"].clone();
    assert_eq!(after, before, "notes reuse measured outcomes");
}

#[test]
fn typescript_survivor_tests_added_to_the_run_owned_test_pass_mutation() {
    let Some((mut model, run)) = at_test_first(false, false) else {
        return;
    };
    model.replay(vec![Call::write("test/new.test.ts", RED_TEST)]);
    assert_eq!(model.one(Call::send("done"))["step"], "build");
    let source = std::fs::read_to_string(model.repo.join("src/shipping.ts")).unwrap();
    model.replay(vec![Call::write(
        "src/shipping.ts",
        source.replace("weightKg > 30", "weightKg >= 30"),
    )]);
    assert_eq!(model.one(Call::send("done"))["step"], "static-checks");
    assert_eq!(model.one(Call::send("done"))["step"], "mutation");
    assert_refusal(&model.one(Call::send("done")), "not-ready");
    // The survivor tests go into the test that test-first created, after its frozen lines.
    let grown = format!(
        "{RED_TEST}test('freight boundary', () => {{\n  assert.equal(shippingFee(29, false), 800);\n  assert.equal(shippingFee(31, false), 9900);\n}});\n"
    );
    model.replay(vec![Call::write("test/new.test.ts", grown.clone())]);
    let state = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let done = model.one(Call::send("done"));
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    // The added tests killed every survivor; no explanation was needed.
    let result: Value =
        serde_json::from_slice(&std::fs::read(state.join("mutation/result.json")).unwrap())
            .unwrap();
    assert!(
        result["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] != "survived"),
        "{result}"
    );
}
