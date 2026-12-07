use crate::support;
use serde_json::{Value, json};
use support::model::{Call, Model};

#[test]
fn javascript_test_first_build_static_and_mutation_without_typescript_tools() {
    if !adlc_conformance::mutator::needs_node("javascript lifecycle") {
        return;
    }
    let mut model = Model::builtin("javascript-lifecycle");
    model.replay(vec![
        Call::write(
            ".adlc/config.json",
            json!({"signing":{"mode":"unsigned"},"test":{"command":"node --test test/fee.test.mjs"}})
                .to_string(),
        ),
        Call::write(
            "src/fee.mjs",
            "export function fee(weight) { return weight > 30 ? 99 : 0; }\n",
        ),
    ]);
    for args in [
        ["add", "."].as_slice(),
        ["commit", "--no-gpg-sign", "-m", "Fixture"].as_slice(),
    ] {
        let output = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&model.repo)
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Charge a fee at weight 30"}),
    ));
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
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
    let spec = "# Fee\n\n## Intent\nCharge a fee at weight 30.\n\n## Done when\nThe fee starts at 30.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `node --test --test-name-pattern=boundary test/fee.test.mjs`\n";
    model.replay(vec![
        Call::write(
            format!(".adlc/changes/{run}/ticket.json"),
            ticket.to_string(),
        ),
        Call::write(format!(".adlc/changes/{run}/spec.md"), spec),
    ]);
    assert_eq!(model.one(Call::send("done"))["step"], "questions");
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
    let test_first = model.one(Call::send("done"));
    assert_eq!(test_first["step"], "test-first", "{test_first}");
    let allowed = model.one(Call::send_with(
        "tool-before",
        json!({"tool":"write","args":{"filePath":"test/fee.test.mjs","content":"test"}}),
    ));
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    model.replay(vec![Call::write(
        "test/fee.test.mjs",
        "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { fee } from '../src/fee.mjs';\ntest('boundary at 30', () => assert.equal(fee(30), 99));\n",
    )]);
    let built = model.one(Call::send("done"));
    assert_eq!(built["step"], "build", "{built}");
    let run_dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let frozen: Value =
        serde_json::from_slice(&std::fs::read(run_dir.join("frozen.json")).unwrap()).unwrap();
    assert!(
        frozen["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["path"] == "test/fee.test.mjs"),
        "{frozen}"
    );
    let denied = model.one(Call::send_with(
        "tool-before",
        json!({"tool":"write","args":{"filePath":"test/fee.test.mjs","content":"changed"}}),
    ));
    assert_eq!(denied["decision"], "deny", "{denied}");
    model.replay(vec![Call::write(
        "src/fee.mjs",
        "export function fee(weight) { return weight >= 30 ? 99 : 0; }\n",
    )]);
    let static_checks = model.one(Call::send("done"));
    assert_eq!(static_checks["step"], "static-checks", "{static_checks}");
    let mutation = model.one(Call::send("done"));
    assert_eq!(mutation["step"], "mutation", "{mutation}");
    let done = model.one(Call::send("done"));
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    for absent in ["package.json", "tsconfig.json", "node_modules"] {
        assert!(!model.repo.join(absent).exists(), "{absent}");
    }
    let static_record = std::fs::read_to_string(run_dir.join("static-checks.json")).unwrap();
    assert!(!static_record.contains("typescript"), "{static_record}");
    let output = run_dir.join("output");
    if output.is_dir() {
        assert!(std::fs::read_dir(output).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("typescript")
        }));
    }
}
