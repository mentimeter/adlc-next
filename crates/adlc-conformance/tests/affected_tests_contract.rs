//! Contract 4, changed tests: before approval, `plan` names each existing test file that
//! uses a code name in the spec. The planner lists it under `## Changed tests` or keeps it
//! with `Unchanged:` under `### Test plan`.
use adlc_conformance::core::{self, Serve};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    serve
        .ask(&input.to_string(), Duration::from_secs(90))
        .unwrap()
}

const SPEC: &str = "# Remove the legacy rows flag

## Intent
Remove the `--legacy-rows` flag. Rows always use the new layout.
Keep the `--session` flag and `--json` output, as set in `schema.rs` and `contract.md`.

## Done when
The tool refuses the `--legacy-rows` flag.

## Out of scope
- Other flags.
{changed}
---

## Appendix

### Test plan
- One test for the refused flag. Test: `tests/refused.rs`
{unchanged}
### Checks
Check 1: `git --version`
";

/// Start a run in a Rust repository whose test file `tests/rows.rs` sets the flag.
fn start(bin: &Path) -> (fixture::Repo, Serve, String, Stub) {
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::create_dir_all(repo.0.join("src")).unwrap();
    std::fs::create_dir_all(repo.0.join("tests")).unwrap();
    repo.commit(
        "Cargo.toml",
        "[package]\nname = \"rows\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    repo.commit(
        "src/lib.rs",
        "pub fn legacy(args: &[&str]) -> bool {\n    args.contains(&\"--legacy-rows\")\n}\n",
    );
    repo.commit(
        "tests/rows.rs",
        "#[test]\nfn old_layout() {\n    assert!(rows::legacy(&[\"--legacy-rows\"]));\n}\n",
    );
    repo.commit(
        "tests/other.rs",
        "#[test]\nfn other() {\n    let session = \"json schema contract\";\n    assert!(!rows::legacy(&[]));\n}\n",
    );
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
        {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
    ]});
    let stub = Stub::start(vec![Response::json(
        200,
        json!({"model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
            (adlc_models::ApiKey::ENV, &key),
        ],
    )
    .unwrap();
    let started = ask(
        &mut serve,
        "start",
        json!({"request":"Remove the legacy rows flag"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_string();
    let change = repo.0.join(format!(".adlc/changes/{run}"));
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    (repo, serve, run, stub)
}

fn write_spec(repo: &fixture::Repo, run: &str, changed: &str, unchanged: &str) {
    let folder = format!(".adlc/changes/{run}");
    let spec = SPEC
        .replace("{changed}", changed)
        .replace("{unchanged}", unchanged);
    std::fs::write(repo.0.join(&folder).join("spec.md"), spec).unwrap();
    commit(repo, run);
}

fn commit(repo: &fixture::Repo, run: &str) {
    let folder = format!(".adlc/changes/{run}");
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
}

/// Call done until the core stops asking to commit its run fields.
fn done(serve: &mut Serve, repo: &fixture::Repo, run: &str) -> Value {
    let mut reply = ask(serve, "done", json!({}));
    if reply["refusal"]["code"] == "uncommitted-changes" {
        commit(repo, run);
        reply = ask(serve, "done", json!({}));
    }
    reply
}

#[test]
fn affected_tests_contract() {
    let Some(bin) = core::bin_or_skip("affected_tests_contract") else {
        return;
    };
    run_affected_tests_contract(&bin);
}

pub fn run_affected_tests_contract(bin: &Path) {
    // The spec removes a flag that an existing test sets, and does not name that test.
    let (repo, mut serve, run, _stub) = start(bin);
    write_spec(&repo, &run, "", "");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("`tests/rows.rs` (holds `legacy-rows`)"),
        "{refused}"
    );
    assert!(message.contains("hint, not proof"), "{refused}");
    // `tests/other.rs` holds only common words that the spec uses as flags and file names.
    assert!(!message.contains("tests/other.rs"), "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("## Changed tests"), "{refused}");
    assert!(
        next.contains("Unchanged: `<test file>`: <reason>"),
        "{refused}"
    );
    assert!(!next.contains("stopped early"), "{refused}");

    // An `Unchanged:` line without a reason keeps nothing.
    write_spec(&repo, &run, "", "- Unchanged: `tests/rows.rs`\n");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");

    // Listed under ## Changed tests, the test is in the approval request.
    write_spec(
        &repo,
        &run,
        "\n## Changed tests\n- `tests/rows.rs`: The legacy rows flag is gone.\n",
        "",
    );
    let approval = done(&mut serve, &repo, &run);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    assert!(approval.to_string().contains("tests/rows.rs"), "{approval}");

    // A test the planner keeps passes `plan` without a ## Changed tests entry.
    let (repo, mut serve, run, _stub) = start(bin);
    write_spec(
        &repo,
        &run,
        "",
        "- Unchanged: `tests/rows.rs`: It checks the old helper, which stays.\n",
    );
    let planned = done(&mut serve, &repo, &run);
    assert_ne!(planned["refusal"]["code"], "not-ready", "{planned}");
    assert_ne!(planned["step"], "plan", "{planned}");
}
