//! Team lint rules from base `REVIEW.md` files run at static checks
//! (contract 11.3, "Team lint rules").
use super::{Scenario, refusal, support};
use adlc_packs::{
    manifest,
    steps::{self, Verdict},
};
use serde_json::{Value, json};

const RULE: &str = r#"{"schema":"adlc.lint/1","rules":[{"id":"no-todo","severity":"error","message":"Source must not hold TODO notes.","fix":"Open an issue and remove the note.","files":["src/**"],"pattern":"TODO"}]}"#;

fn block(rule: &str) -> String {
    format!("Team rules.\n```adlc-lint\n{rule}\n```\n")
}

/// A scenario whose base holds `files` and the given extra config keys.
fn scenario(label: &str, files: &[(&str, &str)], extra: Value) -> Scenario {
    let s = Scenario::new(label, false, "git --version");
    let mut overrides = serde_json::Map::new();
    for pack in manifest::builtin().unwrap() {
        for check in &pack.static_checks {
            if check.lint.is_none() {
                overrides.insert(format!("{}/{}", pack.id, check.id), json!("git --version"));
            }
        }
    }
    let mut config = json!({"test":{"command":"git --version"},"staticChecks":overrides});
    for (key, value) in extra.as_object().into_iter().flatten() {
        config[key] = value.clone();
    }
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    crate::support::commit_config(&s.top);
    for (path, text) in files {
        write(&s, path, text);
    }
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    s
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

fn lint_record(s: &Scenario) -> Value {
    serde_json::from_slice(&std::fs::read(s.state.join("lint.json")).unwrap()).unwrap()
}

#[test]
fn a_base_team_rule_fails_static_checks_on_a_changed_line() {
    let s = scenario("team-lint-error", &[("REVIEW.md", &block(RULE))], json!({}));
    write(&s, "src/sample.ts", "// TODO: remove\nrun();\n");
    let message = refusal(check(&s), "team-no-todo");
    assert!(message.contains("src/sample.ts:1"), "{message}");
    assert!(
        message
            .lines()
            .any(|line| line.starts_with("Static checks: ") && line.ends_with(", team")),
        "{message}"
    );
}

#[test]
fn a_team_rule_only_checks_changed_lines_and_its_own_folder() {
    let s = scenario(
        "team-lint-scope",
        &[
            ("web/REVIEW.md", &block(RULE)),
            ("src/old.ts", "// TODO: kept\n"),
        ],
        json!({}),
    );
    // The rule's `src/**` is `web/src/**` under web/REVIEW.md.
    write(&s, "src/sample.ts", "// TODO: outside web\n");
    write(&s, "src/old.ts", "// TODO: kept\nrun();\n");
    assert_eq!(check(&s), Verdict::Pass);
    write(&s, "web/src/view.ts", "// TODO: inside web\n");
    refusal(check(&s), "team-no-todo");
}

#[test]
fn branch_only_and_uncommitted_team_rules_never_apply() {
    let s = scenario("team-lint-branch", &[("README.md", "Base.\n")], json!({}));
    write(&s, "REVIEW.md", &block(RULE));
    write(&s, "src/sample.ts", "// TODO: remove\n");
    assert_eq!(check(&s), Verdict::Pass, "uncommitted rule");
    support::commit(&s.top);
    assert_eq!(check(&s), Verdict::Pass, "branch-only rule");
}

#[test]
fn review_lint_rules_false_in_the_base_config_turns_team_rules_off() {
    let s = scenario(
        "team-lint-off",
        &[("REVIEW.md", &block(RULE))],
        json!({"review":{"lintRules":false}}),
    );
    write(&s, "src/sample.ts", "// TODO: remove\n");
    assert_eq!(check(&s), Verdict::Pass);
}

#[test]
fn a_block_that_does_not_load_stays_prose_with_a_notice() {
    let bad = r#"{"schema":"adlc.lint/1","rules":[{"id":"no-todo","severity":"error","message":"m","fix":"f","pattern":"TODO","waive":true}]}"#;
    let s = scenario(
        "team-lint-bad",
        &[("REVIEW.md", &format!("{}{}", block(bad), block(RULE)))],
        json!({}),
    );
    write(&s, "src/sample.ts", "// TODO: remove\n");
    // The second block still runs.
    refusal(check(&s), "team-no-todo");
    let notices = lint_record(&s)["teamNotices"].clone();
    assert_eq!(notices.as_array().unwrap().len(), 1, "{notices}");
    assert!(
        notices[0]
            .as_str()
            .unwrap()
            .starts_with("Kept the adlc-lint block 1 in REVIEW.md as prose:"),
        "{notices}"
    );
}

#[test]
fn a_team_rule_in_an_import_runs() {
    let s = scenario(
        "team-lint-import",
        &[
            ("REVIEW.md", "Read @docs/lint.md\n"),
            ("docs/lint.md", &block(RULE)),
        ],
        json!({}),
    );
    write(&s, "src/sample.ts", "// TODO: remove\n");
    refusal(check(&s), "team-no-todo");
}

#[test]
fn the_closing_record_names_team_rules_or_their_opt_out() {
    let base = |s: &Scenario| support::git(&s.top, &["rev-parse", "HEAD"]);
    let none = scenario(
        "team-lint-record-none",
        &[("README.md", "Base.\n")],
        json!({}),
    );
    assert_eq!(
        adlc_packs::team_lint::evidence(&none.top, &base(&none)).unwrap(),
        None
    );
    let on = scenario(
        "team-lint-record-on",
        &[("REVIEW.md", &block(RULE))],
        json!({}),
    );
    let record = adlc_packs::team_lint::evidence(&on.top, &base(&on))
        .unwrap()
        .unwrap();
    assert_eq!(record["schema"], "adlc.rule-pack/1");
    assert_eq!(record["pack"], "team");
    assert_eq!(record["source"], "team-rules");
    assert!(record["digest"].as_str().unwrap().starts_with("sha256:"));
    let off = scenario(
        "team-lint-record-off",
        &[("REVIEW.md", &block(RULE))],
        json!({"review":{"lintRules":false}}),
    );
    let record = adlc_packs::team_lint::evidence(&off.top, &base(&off))
        .unwrap()
        .unwrap();
    assert_eq!(record["source"], "off");
}
