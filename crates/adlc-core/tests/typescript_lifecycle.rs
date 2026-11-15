mod support;
use serde_json::{Value, json};
use std::path::Path;
use support::model::{Call, Model, assert_refusal};

#[test]
fn scripted_typescript_plan_red_build_static_mutation_and_explanations() {
    if !adlc_conformance::mutator::needs_node("typescript lifecycle") {
        return;
    }
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/typescript/test-repo");
    if !fixture.join("node_modules/typescript/bin/tsc").is_file() {
        assert!(
            std::env::var_os("CI").is_none(),
            "install TypeScript fixture dependencies"
        );
        eprintln!(
            "skipped: run npm ci in conformance/packs/typescript/test-repo (typescript lifecycle)"
        );
        return;
    }
    let mut model = Model::builtin("typescript-lifecycle");
    let config = json!({"signing":{"mode":"unsigned"},"test":{"command":"node --test test/new.test.ts test/hollow.test.ts"}});
    let mut calls = vec![Call::write(".adlc/config.json", config.to_string())];
    for file in [
        ".gitignore",
        "package.json",
        "package-lock.json",
        "tsconfig.json",
        "src/shipping.ts",
        "test/hollow.test.ts",
    ] {
        calls.push(Call::write(
            file,
            std::fs::read_to_string(fixture.join(file))
                .unwrap()
                .replace("\r\n", "\n"),
        ));
    }
    model.replay(calls);
    for args in [
        ["add", "."].as_slice(),
        ["commit", "--no-gpg-sign", "-m", "fixture"].as_slice(),
    ] {
        assert!(
            std::process::Command::new("git")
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
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["tests"] = json!({"required":true,"skipReason":""});
    ticket["decisions"] = json!([]);
    let spec = "# Shipping\n\n## Intent\nCharge freight at weight 30.\n\n## Done when\nFreight starts at 30.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `node --test --test-name-pattern=freight test/new.test.ts`\n";
    model.replay(vec![
        Call::write(
            format!(".adlc/changes/{run}/ticket.json"),
            ticket.to_string(),
        ),
        Call::write(format!(".adlc/changes/{run}/spec.md"), spec),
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
    assert_eq!(model.one(Call::send("done"))["step"], "test-first");
    model.replay(vec![Call::write("test/new.test.ts", "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { shippingFee } from '../src/shipping.ts';\ntest('freight at 30', () => assert.equal(shippingFee(30, false), 9900));\n")]);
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
    let before = std::fs::read(&result_path).unwrap();
    let report: Value = serde_json::from_slice(&before).unwrap();
    let survivors: Vec<_> = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect();
    assert!(!survivors.is_empty());
    let notes = |reason: &str| json!({"schema":"adlc.mutation-notes/1","explanations":survivors.iter().map(|m|json!({"mutant":m["id"],"reason":reason})).collect::<Vec<_>>()});
    let path = format!(".adlc/changes/{run}/mutation.json");
    model.replay(vec![Call::write(&path, notes(" ").to_string())]);
    assert_refusal(&model.one(Call::send("done")), "not-ready");
    model.replay(vec![Call::write(&path, notes("This synthetic scenario checks only the fee at weight 30; other boundaries are out of scope.").to_string())]);
    let done = model.one(Call::send("done"));
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    assert_eq!(
        std::fs::read(result_path).unwrap(),
        before,
        "notes reuse measured outcomes"
    );
}
