//! Contract 4, changed tests: before approval, `plan` names each existing test file that
//! uses a code name in the spec. The planner lists it under `## Changed tests` or keeps it
//! with `Unchanged:` under `### Test plan`.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    // The signal judge answers through the harness at start: a behavior change, and a clear request.
    let answer = (op == "start").then(core::behavior_change_verdict);
    core::HarnessJudge::answering(answer).ask(serve, input, Duration::from_secs(90))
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
    start_with(bin, &[])
}

/// Like [`start`], with more committed files before the run starts.
fn start_with(bin: &Path, extra: &[(String, String)]) -> (fixture::Repo, Serve, String, Stub) {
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
    for (path, text) in extra {
        repo.commit(path, text);
    }
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let stub = Stub::start(vec![]);
    let key = ["synthetic", "key"].join("-");
    let gateway = adlc_conformance::core::loopback_gateway(&repo.0.join(".git"), &stub.url());
    let mut serve = Serve::start_with_env(
        bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (gateway[0].0, &gateway[0].1),
            (gateway[1].0, &gateway[1].1),
            ("AI_GATEWAY_API_KEY", &key),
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
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let change = repo.0.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    (repo, serve, run, stub)
}

fn write_spec(repo: &fixture::Repo, run: &str, changed: &str, unchanged: &str) {
    write_spec_text(repo, run, SPEC, changed, unchanged);
}

fn write_spec_text(repo: &fixture::Repo, run: &str, text: &str, changed: &str, unchanged: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let spec = text
        .replace("{changed}", changed)
        .replace("{unchanged}", unchanged);
    std::fs::write(repo.0.join(&folder).join("spec.md"), spec).unwrap();
    commit(repo, run);
}

fn commit(repo: &fixture::Repo, run: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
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
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    write_spec(&repo, &run, "", "");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("\n`tests/rows.rs` holds `legacy-rows`."),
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
    assert!(!next.contains("also read the other tests"), "{refused}");
    // The agent fixes the plan itself or resumes its planner: no new planner dispatch.
    assert!(
        next.starts_with("Fix spec.md in this session, or resume the planner that wrote it. A new planner dispatch is not needed."),
        "{refused}"
    );
    let edit = ask(
        &mut serve,
        "tool-before",
        json!({"tool":"write","args":{"filePath":format!(".adlc/changes/{run_folder}/spec.md")}}),
    );
    assert_eq!(edit["decision"], "allow", "{edit}");

    // An `Unchanged:` line without a reason keeps nothing, and the refusal names the format.
    write_spec(&repo, &run, "", "- Unchanged: `tests/rows.rs`\n");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("keep no file"), "{refused}");
    assert!(
        next.contains("- Unchanged: <reason> with one indented - `<test file>` item per file"),
        "{refused}"
    );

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

    // A short note in parentheses after the path still keeps the file.
    let (repo, mut serve, run, _stub) = start(bin);
    write_spec(
        &repo,
        &run,
        "",
        "- Unchanged: `tests/rows.rs` (old helper): It checks the old helper, which stays.\n",
    );
    let planned = done(&mut serve, &repo, &run);
    assert_ne!(planned["refusal"]["code"], "not-ready", "{planned}");
    assert_ne!(planned["step"], "plan", "{planned}");

    run_hint_scope_and_tries(bin);
    run_hint_ignores_labels_and_local_names(bin);
    run_hint_entry_forms(bin);
    run_hint_binds_names_to_files(bin);
    run_hint_rides_on_plan_rules(bin);
}

/// A plan that other plan rules refuse gets the hint in the same refusal, so one round
/// fixes both. The hint does not make a new plan problem count as a try.
fn run_hint_rides_on_plan_rules(bin: &Path) {
    let (repo, mut serve, run, _stub) = start(bin);
    let prose = SPEC.replace("- Other flags.\n", "- Other flags.\nThe rest stays.\n");
    write_spec_text(&repo, &run, &prose, "", "");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("has text outside a list item"),
        "{refused}"
    );
    assert!(
        message.contains("\n`tests/rows.rs` holds `legacy-rows`."),
        "{refused}"
    );
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("as one `- ` list item"), "{refused}");
    assert!(
        next.contains("Unchanged: `<test file>`: <reason>"),
        "{refused}"
    );
    let flail = ask(&mut serve, "status", json!({}))["flail"]["count"].clone();
    assert_eq!(flail, 0, "{refused}");

    // A new plan problem with the same hint is still free.
    let long = prose.replace(
        "The rest stays.",
        "The rest stays the same as it was before this run, and nothing else in the tool changes at all, including every other flag and output.",
    );
    write_spec_text(&repo, &run, &long, "", "");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let flail = ask(&mut serve, "status", json!({}))["flail"]["count"].clone();
    assert_eq!(flail, 0, "{refused}");

    // Fixing both in one round passes `plan`.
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

/// A word in a string label, a comment or a local variable is no use of a name. A flag still
/// counts as text, and a module reference counts for a file stem.
fn run_hint_ignores_labels_and_local_names(bin: &Path) {
    let extra = [
        (
            "tests/labels.rs".to_string(),
            "// LegacyWriter and timing\n#[test]\nfn labels() {\n    let timing = 1;\n    let base_tests = [\"timing\", \"LegacyWriter\"];\n}\n"
                .to_string(),
        ),
        (
            "tests/uses_module.rs".to_string(),
            "use rows::timing;\n#[test]\nfn uses_module() {}\n".to_string(),
        ),
    ];
    let kept = "- Unchanged: `tests/rows.rs`: It checks the old helper, which stays.\n";
    let text = SPEC.replace(
        "Rows always use the new layout.",
        "Rows always use the new layout. Also drop `LegacyWriter`, `src/timing.rs` and `src/base_tests.rs`.",
    );
    let (repo, mut serve, run, _stub) = start_with(bin, &extra);
    write_spec_text(&repo, &run, &text, "", kept);
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("\n`tests/uses_module.rs` holds `timing`."),
        "{refused}"
    );
    assert!(!message.contains("tests/labels.rs"), "{refused}");
    assert!(!message.contains("`base_tests`"), "{refused}");

    // Keeping the one real match passes `plan`: the labels need no `Unchanged:` lines.
    let kept = format!(
        "{kept}- Unchanged: `tests/uses_module.rs`: It only loads the module, which stays.\n"
    );
    write_spec_text(&repo, &run, &text, "", &kept);
    let planned = done(&mut serve, &repo, &run);
    assert_ne!(planned["refusal"]["code"], "not-ready", "{planned}");
    assert_ne!(planned["step"], "plan", "{planned}");
}

/// A name that the spec names with a test file finds that file only, not a same-named
/// test in another file.
fn run_hint_binds_names_to_files(bin: &Path) {
    let extra = [
        (
            "tests/cli.rs".to_string(),
            "#[test]\nfn usage_errors_exit_2() {}\n".to_string(),
        ),
        (
            "tests/provider.rs".to_string(),
            "#[test]\nfn usage_errors_exit_2() {}\n".to_string(),
        ),
    ];
    let kept = "- Unchanged: `tests/rows.rs`: It checks the old helper, which stays.\n";
    let bound = SPEC.replace(
        "Rows always use the new layout.",
        "Rows always use the new layout.\nChange `usage_errors_exit_2` in `tests/cli.rs`.",
    );
    let (repo, mut serve, run, _stub) = start_with(bin, &extra);
    write_spec_text(&repo, &run, &bound, "", kept);
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("\n`tests/cli.rs` holds `usage_errors_exit_2`."),
        "{refused}"
    );
    assert!(!message.contains("tests/provider.rs"), "{refused}");

    // Listed under ## Changed tests, the bound test needs no `Unchanged:` line for the other file.
    write_spec_text(
        &repo,
        &run,
        &bound,
        "\n## Changed tests\n- `tests/cli.rs`: `usage_errors_exit_2` expects exit 2.\n",
        kept,
    );
    let planned = done(&mut serve, &repo, &run);
    assert_eq!(planned["step"], "plan-approval", "{planned}");

    // Named without a file, the same name finds both files.
    let free = SPEC.replace(
        "Rows always use the new layout.",
        "Rows always use the new layout.\nChange `usage_errors_exit_2`.",
    );
    let (repo, mut serve, run, _stub) = start_with(bin, &extra);
    write_spec_text(&repo, &run, &free, "", kept);
    let refused = done(&mut serve, &repo, &run);
    let message = refused["refusal"]["message"].as_str().unwrap();
    for file in ["tests/cli.rs", "tests/provider.rs"] {
        assert!(
            message.contains(&format!("\n`{file}` holds `usage_errors_exit_2`.")),
            "{refused}"
        );
    }
}

/// A kept file may have words after its path, an entry may wrap over several lines, and a
/// test that only calls a helper the plan reads is kept with its own entry.
fn run_hint_entry_forms(bin: &Path) {
    for unchanged in [
        "- Unchanged: `tests/rows.rs` unit tests: It checks the old helper, which stays.\n",
        "- Unchanged: `tests/rows.rs`\n  unit tests: It checks the old helper,\n  which stays.\n",
        "- Unchanged: It checks the old helper, which stays.\n  - `tests/rows.rs`\n",
    ] {
        let (repo, mut serve, run, _stub) = start(bin);
        write_spec(&repo, &run, "", unchanged);
        let planned = done(&mut serve, &repo, &run);
        assert_ne!(
            planned["refusal"]["code"], "not-ready",
            "{unchanged}: {planned}"
        );
        assert_ne!(planned["step"], "plan", "{unchanged}: {planned}");
    }

    // A test that only calls a helper the plan reads.
    let extra = [(
        "tests/cache.rs".to_string(),
        "#[test]\nfn cache() {\n    let _ = rows::load_rows_cache();\n}\n".to_string(),
    )];
    let (repo, mut serve, run, _stub) = start_with(bin, &extra);
    let kept = "- Unchanged: `tests/rows.rs`: It checks the old helper, which stays.\n";
    let text = SPEC.replace(
        "Rows always use the new layout.",
        "Rows always use the new layout, read through `load_rows_cache`.",
    );
    write_spec_text(&repo, &run, &text, "", kept);
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("\n`tests/cache.rs` holds `load_rows_cache`."),
        "{refused}"
    );
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("only calls a helper which the plan reads without changing"),
        "{refused}"
    );
    let kept = format!(
        "{kept}- Unchanged: `tests/cache.rs` unit tests: It only calls the helper, which the plan reads.\n"
    );
    write_spec_text(&repo, &run, &text, "", &kept);
    let planned = done(&mut serve, &repo, &run);
    assert_ne!(planned["refusal"]["code"], "not-ready", "{planned}");
    assert_ne!(planned["step"], "plan", "{planned}");
}

/// The hint skips std, common and short names, names every match at once, accepts one
/// `Unchanged:` line for several files, and adds no try while it names a new file.
fn run_hint_scope_and_tries(bin: &Path) {
    let mut extra = vec![
        (
            "tests/writer.rs".to_string(),
            "#[test]\nfn writer() {\n    let _ = rows::LegacyWriter::new();\n}\n".to_string(),
        ),
        (
            "tests/std_only.rs".to_string(),
            "#[test]\nfn std_only() {\n    let _ = (\"serde_json\", \"symlink_metadata\", \"to_json\", \"verbs\");\n}\n"
                .to_string(),
        ),
        (
            "tests/short.rs".to_string(),
            "#[test]\nfn short() {\n    let _ = (\"--mode\", \"state\");\n}\n".to_string(),
        ),
    ];
    for n in 0..=10 {
        extra.push((
            format!("tests/shared_{n}.rs"),
            "#[test]\nfn shared() {\n    let _ = rows::shared_store();\n}\n".to_string(),
        ));
    }
    let (repo, mut serve, run, _stub) = start_with(bin, &extra);
    let text = SPEC.replace(
        "Rows always use the new layout.",
        "Rows always use the new layout. Also drop `LegacyWriter`, `serde_json`, `std::fs::symlink_metadata`, `to_json`, `src/verbs.rs`, `shared_store`, `--mode` and `--state`.",
    );
    let flail = |serve: &mut Serve| ask(serve, "status", json!({}))["flail"]["count"].clone();

    // One refusal names both real matches. It adds no try, as each file is new.
    write_spec_text(&repo, &run, &text, "", "");
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("\n`tests/rows.rs` holds `legacy-rows`."),
        "{refused}"
    );
    assert!(
        message.contains("\n`tests/writer.rs` holds `LegacyWriter`."),
        "{refused}"
    );
    for skipped in ["std_only", "short", "shared_"] {
        assert!(!message.contains(skipped), "{refused}");
    }
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("Too many tests hold `shared_store`"),
        "{refused}"
    );
    assert_eq!(flail(&mut serve), 0, "{refused}");

    // The same file again, with nothing new, counts as usual.
    write_spec_text(
        &repo,
        &run,
        &text,
        "",
        "- Unchanged: `tests/rows.rs`: It checks the old helper, which stays.\n",
    );
    let refused = done(&mut serve, &repo, &run);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(!message.contains("tests/rows.rs"), "{refused}");
    assert!(message.contains("`tests/writer.rs`"), "{refused}");
    assert_eq!(flail(&mut serve), 1, "{refused}");

    // One `Unchanged:` line keeps both files. The ## Changed tests entry asks for approval.
    write_spec_text(
        &repo,
        &run,
        &text,
        "\n## Changed tests\n- `tests/short.rs`: The mode flag goes.\n",
        "- Unchanged: `tests/rows.rs` and `tests/writer.rs`: They check helpers that stay.\n",
    );
    let planned = done(&mut serve, &repo, &run);
    assert_ne!(planned["refusal"]["code"], "not-ready", "{planned}");
    assert_ne!(planned["step"], "plan", "{planned}");

    // The names that the hint did not check went to the planner, not to the owner.
    assert_eq!(planned["step"], "plan-approval", "{planned}");
    assert!(
        !planned.to_string().contains("Too many tests hold"),
        "{planned}"
    );
    assert!(
        !planned.to_string().contains("existing-tests hint"),
        "{planned}"
    );
}
