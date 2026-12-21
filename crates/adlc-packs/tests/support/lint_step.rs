use super::{Scenario, refusal, support};
use adlc_packs::{
    manifest,
    steps::{self, Verdict},
};
use serde_json::{Value, json};

#[test]
#[cfg(any(unix, windows))]
fn lint_skips_source_below_a_symlinked_parent_folder() {
    let s = scenario(false);
    write(&s, "src/replaced/nested/sample.ts", "run();\n");
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    let outside = support::scratch("lint-outside-parent");
    let target = outside.join("folder");
    std::fs::create_dir_all(target.join("nested")).unwrap();
    std::fs::write(target.join("nested/sample.ts"), "eval(source);\n").unwrap();
    let link = s.top.join("src/replaced");
    std::fs::rename(&link, s.state.join("original-parent")).unwrap();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&target, &link);
    if let Err(error) = linked {
        eprintln!("skipped: cannot create the lint fixture directory symlink: {error}");
        return;
    }
    assert_eq!(check(&s), Verdict::Pass);
}

#[test]
#[cfg(any(unix, windows))]
fn lint_skips_symlinks_to_source_outside_the_repository() {
    let s = scenario(false);
    let outside = support::scratch("lint-outside");
    let target = outside.join("sample.ts");
    std::fs::write(&target, "eval(source);\n").unwrap();
    let link = s.top.join("src/link.ts");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&target, &link);
    if let Err(error) = linked {
        eprintln!("skipped: cannot create the lint fixture symlink: {error}");
        return;
    }
    assert_eq!(check(&s), Verdict::Pass);
}

fn scenario(replace: bool) -> Scenario {
    let scenario = Scenario::new("lint", false, "git --version");
    let mut overrides = serde_json::Map::new();
    for pack in manifest::builtin().unwrap() {
        for check in &pack.static_checks {
            if check.id != "security-lint" || replace {
                overrides.insert(format!("{}/{}", pack.id, check.id), json!("git --version"));
            }
        }
    }
    std::fs::write(
        scenario.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version"},"staticChecks":overrides}).to_string(),
    )
    .unwrap();
    crate::support::commit_config(&scenario.top);
    scenario
}

fn write(s: &Scenario, path: &str, text: &str) {
    let path = s.top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn check(s: &Scenario) -> Verdict {
    assert_eq!(steps::record_minimal(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
    steps::static_checks(&ctx)
}

#[test]
fn disable_comments_cannot_hide_eval_and_blanket_alone_is_refused() {
    let s = scenario(false);
    for comment in [
        "// oxlint-disable-next-line",
        "// eslint-disable-next-line",
        "/* eslint-disable */",
    ] {
        write(&s, "src/sample.ts", &format!("{comment}\neval(source);\n"));
        let message = refusal(check(&s), "code-from-string");
        assert!(message.contains("adlc-lint"));
        assert!(message.contains("Fix:"));
    }
    write(&s, "src/sample.ts", "/* eslint-disable */\n");
    refusal(check(&s), "lint-off-blanket");
}

#[test]
fn unchanged_eval_passes_and_advice_is_a_diagnostic_not_evidence() {
    let s = scenario(false);
    write(&s, "src/sample.ts", "eval(source);\n");
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    write(
        &s,
        "src/changed.ts",
        "const pattern = new RegExp(source);\n",
    );
    std::fs::write(s.state.join("lint.json"), "planted invalid report").unwrap();
    assert_eq!(check(&s), Verdict::Pass);
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("lint.json")).unwrap()).unwrap();
    assert_eq!(report["schema"], "adlc.lint-report/1");
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "regex-from-input" && f["severity"] == "advice")
    );
}

#[test]
fn own_ignores_need_a_reason_and_a_planted_report_does_not_skip_checks() {
    let s = scenario(false);
    write(
        &s,
        "src/sample.ts",
        "// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions\neval(source);\n",
    );
    assert_eq!(check(&s), Verdict::Pass);
    write(
        &s,
        "src/sample.ts",
        "// adlc-lint-ignore code-from-string\neval(source);\n",
    );
    std::fs::write(
        s.state.join("lint.json"),
        r#"{"schema":"adlc.lint-report/1","findings":[]}"#,
    )
    .unwrap();
    refusal(check(&s), "ignore-needs-reason");
}

fn secret() -> String {
    ["ghp_", &"a".repeat(36)].concat()
}

fn oversized_rename_scenario() -> (Scenario, String) {
    // Isolate the common text-size check from the pack's separate parse budget.
    let s = scenario(true);
    let text = format!("//{}\n", "x".repeat(1021)).repeat(5 * 1024 + 1);
    write(&s, "src/big.rs", &text);
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    (s, text)
}

#[test]
fn oversized_pure_git_rename_passes_and_a_mode_change_or_an_edit_is_refused() {
    let (s, text) = oversized_rename_scenario();
    support::git(&s.top, &["mv", "src/big.rs", "src/moved.rs"]);
    assert_eq!(check(&s), Verdict::Pass);
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("lint.json")).unwrap()).unwrap();
    assert!(
        report["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "src/moved.rs")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let moved = s.top.join("src/moved.rs");
        std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o755)).unwrap();
        refusal(check(&s), "lint-incomplete");
        std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    write(&s, "src/moved.rs", &format!("{text}// changed line\n"));
    refusal(check(&s), "lint-incomplete");
}

/// Renames `from` to each of `targets` in turn and expects each rename to be refused.
fn assert_oversized_type_rename_is_refused(
    from: &str,
    targets: &[&str],
    contents: &str,
    on_base: bool,
) {
    let s = scenario(true);
    write(&s, from, contents);
    if on_base {
        // Existing oversized source is allowed on the base, not as a new file.
        support::commit(&s.top);
        adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    }
    assert_eq!(check(&s), Verdict::Pass, "the first run must allow {from}");
    if !on_base {
        support::commit(&s.top);
    }
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    let mut current = from;
    for to in targets {
        std::fs::create_dir_all(s.top.join(to).parent().unwrap()).unwrap();
        support::git(&s.top, &["mv", current, to]);
        let verdict = check(&s);
        assert!(
            matches!(&verdict, Verdict::NotReady { message, .. } if message.contains("lint-incomplete")),
            "{from} renamed to {to}: {verdict:?}"
        );
        current = to;
    }
}

fn oversized_hidden_code() -> String {
    format!(
        "{}\nhttps://reader:{}@example.invalid\n.adlc/changes/T/spec.md\n#![allow(warnings)]\n{}",
        secret(),
        ["synthetic", "Value42"].concat(),
        "x".repeat(5 * 1024 * 1024)
    )
}

#[test]
fn oversized_lockfile_renamed_to_python_or_shell_is_refused() {
    assert_oversized_type_rename_is_refused(
        "vendor/input.lock",
        &["tools/input.py", "tools/input.sh"],
        &oversized_hidden_code(),
        false,
    );
}

#[test]
fn oversized_rename_from_a_smaller_base_is_refused() {
    let s = scenario(true);
    let text = format!("//{}\n", "x".repeat(1021)).repeat(3 * 1024);
    write(&s, "src/big.rs", &text);
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    support::git(&s.top, &["mv", "src/big.rs", "src/moved.rs"]);
    write(&s, "src/moved.rs", &format!("{text}{text}"));
    refusal(check(&s), "lint-incomplete");
}

#[test]
fn oversized_package_lock_bump_passes() {
    let s = scenario(false);
    write(&s, "package-lock.json", "{}\n");
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    write(
        &s,
        "package-lock.json",
        &format!("{{\"data\":\"{}\"}}\n", "x".repeat(5 * 1024 * 1024)),
    );
    assert_eq!(check(&s), Verdict::Pass);
}

#[test]
fn rust_and_unowned_workflow_files_are_checked() {
    let s = scenario(false);
    write(
        &s,
        "src/lib.rs",
        "fn configure() { client.danger_accept_invalid_certs(true); }\n",
    );
    refusal(check(&s), "tls-checks-off");
    write(&s, "src/lib.rs", "fn configure() {}\n");
    write(
        &s,
        ".github/workflows/x.yml",
        &format!("env:\n  VALUE: {}\n", secret()),
    );
    refusal(check(&s), "secret-token-format");
}

#[test]
fn replacement_skips_only_pack_rules_and_is_recorded() {
    let s = scenario(true);
    write(
        &s,
        "src/sample.ts",
        "eval(source);\n// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions\neval(other);\n",
    );
    assert_eq!(check(&s), Verdict::Pass);
    let replaced = steps::replaced_checks(&s.state).unwrap();
    assert!(
        replaced
            .iter()
            .any(|r| r["check"] == "typescript/security-lint" && r["command"] == "git --version")
    );
    write(
        &s,
        "src/sample.ts",
        &format!("eval(source);\nconst value = '{}';\n", secret()),
    );
    refusal(check(&s), "secret-token-format");
}

#[test]
fn lint_failures_show_fifty_errors_and_count_the_rest() {
    let s = scenario(false);
    write(&s, "src/sample.ts", &"eval(source);\n".repeat(53));
    let message = refusal(check(&s), "and 3 more");
    assert_eq!(message.matches("[code-from-string]").count(), 50);
    let report: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("lint.json")).unwrap()).unwrap();
    assert_eq!(report["findings"].as_array().unwrap().len(), 53);
}

fn set_lint_ignore(s: &Scenario, ignore: Value) {
    let path = s.top.join(".adlc/config.json");
    let mut config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    config["lint"] = json!({ "ignore": ignore });
    std::fs::write(path, config.to_string()).unwrap();
    crate::support::commit_config(&s.top);
}

fn synthetic_value() -> String {
    let alphabet: Vec<char> = ('a'..='z').chain('A'..='Z').chain('0'..='9').collect();
    (0..24)
        .map(|i| alphabet[(i * 17 + 5) % alphabet.len()])
        .collect()
}

#[test]
fn config_lint_ignore_covers_json_and_needs_a_reason_and_a_narrow_glob() {
    let s = scenario(false);
    write(
        &s,
        "fixtures/keys.json",
        &format!("{{\"api_key\":\"{}\"}}\n", synthetic_value()),
    );
    refusal(check(&s), "secret-assigned-value");
    let entry = |paths: Value, reason: &str| json!([{"rules":["secret-assigned-value"],"paths":paths,"reason":reason}]);
    set_lint_ignore(
        &s,
        entry(
            json!(["fixtures/*.json"]),
            "Fixture keys here are synthetic test data",
        ),
    );
    assert_eq!(check(&s), Verdict::Pass);
    set_lint_ignore(&s, entry(json!(["fixtures/*.json"]), "false positive"));
    refusal(check(&s), "lint.ignore[0].reason");
    set_lint_ignore(
        &s,
        entry(
            json!(["**/*.json"]),
            "Fixture keys here are synthetic test data",
        ),
    );
    refusal(check(&s), "matches too broadly");
    set_lint_ignore(
        &s,
        json!([{"rules":["no-such-rule"],"paths":["fixtures/*.json"],"reason":"Fixture keys here are synthetic test data"}]),
    );
    refusal(check(&s), "unknown rule `no-such-rule`");
}

/// Write `packs` into the scenario config, commit it and make that commit the run base.
fn with_base_packs(s: &Scenario, packs: Value) {
    let path = s.top.join(".adlc/config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["packs"] = packs;
    std::fs::write(&path, config.to_string()).unwrap();
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
}

#[test]
fn a_rule_that_the_base_turns_off_does_not_run_and_the_other_rules_do() {
    let s = scenario(false);
    with_base_packs(
        &s,
        json!({"use": ["accessibility", "rust-lint", "typescript-lint"],
            "off": [{"rule": "typescript-lint/code-from-string",
                "reason": "This fixture evaluates trusted generated expressions only"}]}),
    );
    write(&s, "src/sample.ts", "eval(source);\n");
    assert_eq!(check(&s), Verdict::Pass);
    // The same file with a disable comment still meets the rules that stay on.
    write(&s, "src/sample.ts", "/* eslint-disable */\neval(source);\n");
    refusal(check(&s), "lint-off-blanket");
}

#[test]
fn a_rule_turned_off_only_in_the_working_tree_still_runs() {
    let s = scenario(false);
    with_base_packs(
        &s,
        json!({"use": ["accessibility", "rust-lint", "typescript-lint"]}),
    );
    let path = s.top.join(".adlc/config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["packs"]["off"] = json!([{"rule": "typescript-lint/code-from-string",
        "reason": "This fixture evaluates trusted generated expressions only"}]);
    std::fs::write(&path, config.to_string()).unwrap();
    crate::support::commit_config(&s.top);
    write(&s, "src/sample.ts", "eval(source);\n");
    refusal(check(&s), "code-from-string");
}

#[test]
fn every_pack_off_at_the_base_still_runs_the_lint_core() {
    let s = scenario(false);
    with_base_packs(&s, json!({"use": []}));
    // No pack rule runs.
    write(&s, "src/sample.ts", "eval(source);\n");
    assert_eq!(check(&s), Verdict::Pass);
    // The core still refuses a blanket disable comment and an ignore without a reason.
    write(&s, "src/sample.ts", "/* eslint-disable */\neval(source);\n");
    refusal(check(&s), "lint-off-blanket");
    write(
        &s,
        "src/sample.ts",
        "// adlc-lint-ignore code-from-string\neval(source);\n",
    );
    refusal(check(&s), "ignore-needs-reason");
}

#[test]
fn static_checks_and_built_snapshot_exempt_unchanged_ignore_baseline_files() {
    let s = scenario(false);
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    // Build synthetic high-entropy values at run time so no credential-shaped literal is committed.
    let synthetic = |seed: usize| -> String {
        const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        (0..28)
            .map(|i| CHARS[(i * 17 + seed * 7 + 3) % CHARS.len()] as char)
            .collect()
    };
    let secret_v1 = format!("{{\"api_key\":\"{}\"}}\n", synthetic(1));
    let secret_v2 = format!("{{\"api_key\":\"{}\"}}\n", synthetic(2));
    let blanket_v1 = "/* eslint-disable */\nexport const x = 1;\n";
    let blanket_v2 = "/* eslint-disable */\nexport const x = 2;\n";

    write(&s, ".git/info/exclude", ".local-tool/\n");
    write(&s, ".local-tool/settings.json", &secret_v1);
    write(&s, "generated/out/.gitignore", "*.js\n.gitignore\n");
    write(&s, "generated/out/route.js", blanket_v1);
    write(&s, ".tool-cache/.gitignore", "*\n");
    write(&s, ".tool-cache/route.js", blanket_v1);

    let baseline = adlc_evidence::ignore_baseline::current(&s.top, &s.top.join(".git")).unwrap();
    adlc_evidence::ignore_baseline::save(&s.state, &baseline).unwrap();

    write(&s, "src/change.ts", "export const ok = 1;\n");
    support::commit(&s.top);

    let base = adlc_packs::changes::base(&s.state).unwrap();
    assert_eq!(
        adlc_packs::changes::changed_files_in(&s.top, &s.state, &base).unwrap(),
        ["src/change.ts"]
    );
    assert_eq!(check(&s), Verdict::Pass);

    let built: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("built.json")).unwrap()).unwrap();
    let built_paths: Vec<&str> = built["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert_eq!(built_paths, ["src/change.ts"]);

    // Editing a file inside a tool-owned folder never counts (contract §9.2).
    write(&s, ".tool-cache/route.js", blanket_v2);
    assert_eq!(check(&s), Verdict::Pass);

    // Editing a locally excluded file after start must stop exempting it.
    write(&s, ".local-tool/settings.json", &secret_v2);
    refusal(check(&s), "secret-assigned-value");
    write(&s, ".local-tool/settings.json", &secret_v1);
    assert_eq!(check(&s), Verdict::Pass);

    // Editing a file hidden by an untracked non-tool-owned .gitignore after start must stop exempting it.
    write(&s, "generated/out/route.js", blanket_v2);
    refusal(check(&s), "lint-off-blanket");
    write(&s, "generated/out/route.js", blanket_v1);
    assert_eq!(check(&s), Verdict::Pass);

    // Staging a baseline file tracks it, so it is no longer exempt even with unchanged bytes.
    support::git(&s.top, &["add", "-f", ".local-tool/settings.json"]);
    refusal(check(&s), "secret-assigned-value");
}
