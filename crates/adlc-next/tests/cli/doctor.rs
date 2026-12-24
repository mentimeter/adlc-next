// Several helpers serve only the Unix tests in this file.
#![cfg_attr(not(unix), allow(dead_code))]
use crate::fixture as evidence_support;
use crate::support;
use std::path::Path;
use std::process::Output;
use support::{BIN, scratch_repo};

fn doctor(root: &Path, xdg: bool, path: &Path) -> Output {
    let mut c = support::command();
    c.arg("doctor")
        .env("HOME", root)
        .env("ADLC_NEXT_SETTINGS", settings_file(root))
        .env_remove("USERPROFILE")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("GH_CONFIG_DIR")
        .env("PATH", path)
        .env_remove("ADLC_NEXT_BIN");
    if xdg {
        c.env("XDG_CONFIG_HOME", root.join("config"));
    } else {
        c.env_remove("XDG_CONFIG_HOME");
    }
    c.output().unwrap()
}
/// The folder of the binary under test. It also holds a stand-in `opencode`, so doctor sees OpenCode.
fn binary_dir() -> &'static Path {
    support::opencode_beside_binary()
}

/// The personal settings file under the scratch home, which holds the harness record.
fn settings_file(root: &Path) -> std::path::PathBuf {
    root.join(".config/adlc/settings.json")
}

/// Records OpenCode as set up, as `adlc-next setup opencode` does. Doctor refreshes only the
/// harnesses that are set up.
fn set_up_opencode(root: &Path) {
    let file = settings_file(root);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, r#"{"harnesses":{"opencode":"on"}}"#).unwrap();
}

/// Puts a stand-in `opencode` in `dir`, so a PATH that holds only `dir` finds OpenCode.
fn stub_opencode(dir: &Path) {
    support::write_opencode_stand_in(dir, 0o700);
}

fn model_doctor(root: &Path) -> Output {
    let mut paths = vec![binary_dir().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = support::command();
    command
        .arg("doctor")
        .current_dir(root)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env_remove("USERPROFILE")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("GH_CONFIG_DIR")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .env_remove("ADLC_NEXT_BIN")
        .env("PATH", std::env::join_paths(paths).unwrap());
    command.output().unwrap()
}

#[test]
fn doctor_reports_ignored_run_documents() {
    let root = scratch_repo("doctor-ignored-documents");
    std::fs::write(root.join(".gitignore"), ".adlc/*\n").unwrap();
    let output = model_doctor(&root);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let row = text
        .lines()
        .find(|line| line.starts_with("run-documents:"))
        .unwrap();
    assert!(row.contains("missing:") && row.contains("Fix:"), "{row}");
    assert!(row.contains(".gitignore:1:.adlc/*"), "{row}");
    assert!(
        row.contains("`!/.adlc/changes/`") && row.contains("adlc-next init"),
        "{row}"
    );
}

#[test]
fn doctor_reports_run_documents_ok() {
    let root = scratch_repo("doctor-committable-documents");
    // A root allow rule also overrides any excludes inherited by this helper.
    std::fs::write(
        root.join(".gitignore"),
        "!/.adlc/\n!/.adlc/changes/\n!/.adlc/changes/**\n",
    )
    .unwrap();
    let output = model_doctor(&root);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let row = text.find("run-documents: ok\n").unwrap();
    assert!(row < text.find("model planner:").unwrap(), "{text}");
    assert!(row < text.find("\nsigning: note:").unwrap(), "{text}");
}

#[test]
fn doctor_lists_all_roles() {
    let root = scratch_repo("doctor-model-roles");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"cheap":"acme/small","mid":["acme/mid","globex/mid"],"frontier":"globex/large"},"effort":{"mid":"medium"},"roles":{"planner":{"model":"globex/planner","effort":"high"},"reviewer.tests":"cheap","reviewer.security":"frontier"}}}"#).unwrap();
    let output = model_doctor(&root);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("model "))
        .collect();
    assert_eq!(lines.len(), 14, "{text}");
    for role in [
        "planner",
        "builder",
        "verifier",
        "fixer",
        "second-opinion",
        "premortem",
        "approver",
        "judge",
        "tour",
        "reviewer",
        "reviewer.tests",
        "reviewer.security",
        "reviewer.fix cheap",
        "reviewer.fix mid",
    ] {
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.starts_with(&format!("model {role}:")))
                .count(),
            1,
            "{text}"
        );
    }
    assert!(
        text.contains("model planner: globex/planner (pinned, effort: high)"),
        "{text}"
    );
    assert!(
        text.contains("model builder: acme/mid (mid, effort: medium)"),
        "{text}"
    );
    assert!(
        text.contains("model reviewer: globex/mid (mid, effort: medium)"),
        "{text}"
    );
    for tier in ["cheap", "mid"] {
        assert!(
            text.contains(&format!(
                "model reviewer.fix {tier}: globex/mid (mid, effort: medium)"
            )),
            "{text}"
        );
    }
    let judge = lines
        .iter()
        .find(|line| line.starts_with("model judge:"))
        .unwrap();
    assert_eq!(*judge, "model judge: acme/small (cheap, effort: default)");
    let root = scratch_repo("doctor-default-model-roles");
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    for line in [
        "model planner: anthropic/claude-opus-5.5",
        "model builder: anthropic/claude-sonnet-5.5",
        "model reviewer.security: openai/gpt-6.2-sol",
        "model reviewer.tests: google/gemini-4-argon",
        "model reviewer.dismissal: openai/gpt-6.2-sol",
        "model reviewer.fix cheap: openai/gpt-6-luna",
        "model reviewer.fix mid: openai/gpt-6.2-sol",
        "model premortem: openai/gpt-6.1-terra",
        "model approver: openai/gpt-6.2-sol",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

#[test]
fn doctor_keeps_pins_and_shows_same_family_advice() {
    let root = scratch_repo("doctor-pinned-models");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"mid":["acme/mid","globex/mid"]},"roles":{"reviewer":{"model":"acme/default","effort":"high"},"reviewer.tests":"acme/tests","judge":"acme/judge"}}}"#).unwrap();
    let output = model_doctor(&root);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    for (name, model, effort) in [
        ("reviewer", "acme/default", "high"),
        ("reviewer.tests", "acme/tests", "default"),
    ] {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("model {name}:")))
            .unwrap();
        assert!(
            line.contains(&format!("{model} (pinned, effort: {effort})")),
            "{line}"
        );
        assert!(line.contains(&format!("Kept pinned {model}")), "{line}");
        assert!(line.contains("family (acme)"), "{line}");
        assert!(line.contains("use a strength"), "{line}");
    }
    assert!(
        text.contains("model judge: acme/judge (pinned, effort: default)\n"),
        "{text}"
    );
    for tier in ["cheap", "mid"] {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("model reviewer.fix {tier}:")))
            .unwrap();
        assert!(
            line.contains("acme/default (pinned, effort: high)"),
            "{line}"
        );
        assert!(line.contains("models.roles sets every tier"), "{line}");
    }
    let root = scratch_repo("doctor-pinned-fix-model");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"models":{"roles":{"reviewer.fix":"globex/fix"}}}"#,
    )
    .unwrap();
    let output = model_doctor(&root);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    for tier in ["cheap", "mid"] {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("model reviewer.fix {tier}:")))
            .unwrap();
        assert!(
            line.contains("globex/fix (pinned, effort: default)"),
            "{line}"
        );
        assert!(line.contains("models.roles sets every tier"), "{line}");
    }
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("model reviewer.fix:")),
        "{text}"
    );
}

#[test]
fn doctor_marks_virtual_families_and_unused_prefixes() {
    let root = scratch_repo("doctor-virtual-families");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"cheap":"acme/small","mid":"virt/mid","frontier":"virt/frontier"},"virtualFamilies":["virt","spare"]}}"#).unwrap();
    let output = model_doctor(&root);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let line = |name: &str| {
        text.lines()
            .find(|line| line.starts_with(&format!("model {name}:")))
            .unwrap()
            .to_string()
    };
    let mark = "virtual family: counts as its own family, independence assumed";
    let builder = line("builder");
    assert!(
        builder.starts_with("model builder: virt/mid (mid"),
        "{builder}"
    );
    assert!(builder.contains(mark), "{builder}");
    let reviewer = line("reviewer");
    assert!(reviewer.contains("virt/frontier"), "{reviewer}");
    assert!(reviewer.contains(mark), "{reviewer}");
    assert!(!reviewer.contains("Only one family"), "{reviewer}");
    let judge = line("judge");
    assert!(!judge.contains(mark), "{judge}");
    assert!(
        text.contains("models: note: models.virtualFamilies lists spare, but no configured model uses a spare/ model."),
        "{text}"
    );
    assert!(!text.contains("lists virt,"), "{text}");
}

/// The built-in `models` sets of earlier releases, as `init` once copied them into a repository.
fn earlier_model_defaults() -> Vec<(&'static str, serde_json::Value)> {
    let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let first = json(
        r#"{"strengths":{"cheap":"openai/gpt-6-luna","mid":["openai/gpt-6.1-sol","anthropic/claude-sonnet-5.5"],"frontier":"anthropic/claude-opus-5.5"}}"#,
    );
    let mut second = first.clone();
    second["strengths"]["mid"][0] = "openai/gpt-6.2-sol".into();
    let mut third = second.clone();
    third["virtualFamilies"] = serde_json::json!([]);
    let mut fourth = third.clone();
    fourth["strengths"]["mid"] =
        serde_json::json!(["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol"]);
    let mut fifth = fourth.clone();
    fifth["roles"] = json(
        r#"{
        "planner": "anthropic/claude-opus-5.5",
        "builder": "anthropic/claude-sonnet-5.5",
        "reviewer.security": {"model": "anthropic/claude-sonnet-5.5", "fallback": "openai/gpt-6.2-sol"},
        "reviewer.tests": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
        "reviewer.dismissal": {"model": "openai/gpt-6.2-sol", "fallback": "google/gemini-4-argon"},
        "verifier": "openai/gpt-6.2-sol",
        "fixer": "anthropic/claude-sonnet-5.5",
        "second-opinion": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
        "premortem": "openai/gpt-6.1-terra",
        "approver": "openai/gpt-6.2-sol",
        "tour": "anthropic/claude-sonnet-5.5"
    }"#,
    );
    let mut sixth = fifth.clone();
    sixth["roles"]["reviewer.correctness"] =
        json(r#"{"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"}"#);
    sixth["roles"]["reviewer.contract"] = sixth["roles"]["reviewer.correctness"].clone();
    sixth["roles"]["verifier"] = "deepseek/deepseek-v4.1-flash-1214".into();
    let mut seventh = sixth.clone();
    seventh["roles"]["reviewer.fix"] = "mid".into();
    vec![
        ("first", first),
        ("second", second),
        ("third", third),
        ("fourth", fourth),
        ("fifth", fifth),
        ("sixth", sixth),
        ("seventh", seventh),
    ]
}

#[test]
fn doctor_notes_an_old_copy_of_the_model_defaults() {
    let marker = "earlier built-in set";
    let mut rows = vec![];
    for (name, set) in earlier_model_defaults() {
        rows.push((format!("{name} set"), set.clone(), true));
        rows.push((format!("{name} set, pretty printed"), set.clone(), true));
        let mut changed = set.clone();
        changed["virtualFamilies"] = serde_json::json!(["virt"]);
        rows.push((
            format!("{name} set with virtualFamilies changed"),
            changed,
            false,
        ));
        if set.get("roles").is_some() {
            let mut changed = set.clone();
            changed["roles"]["builder"] = "anthropic/claude-opus-5.5".into();
            rows.push((format!("{name} set with a changed role"), changed, false));
        } else {
            let mut changed = set.clone();
            changed["strengths"]["frontier"] = "anthropic/claude-opus-6".into();
            rows.push((
                format!("{name} set with a changed strength"),
                changed,
                false,
            ));
        }
    }
    let last = earlier_model_defaults().pop().unwrap().1;
    let mut extra = last.clone();
    extra["effort"] = serde_json::json!({"mid":"high"});
    rows.push(("an added effort".into(), extra, false));
    let mut shorter = last.clone();
    shorter["roles"].as_object_mut().unwrap().remove("tour");
    rows.push(("a removed role".into(), shorter, false));
    rows.push((
        "only families".into(),
        serde_json::json!({"families":["anthropic"]}),
        false,
    ));
    rows.push(("an empty section".into(), serde_json::json!({}), false));
    for (label, models, noted) in rows {
        let root = scratch_repo("doctor-earlier-models");
        std::fs::create_dir_all(root.join(".adlc")).unwrap();
        let config = serde_json::json!({"models": models});
        let text = if label.contains("pretty printed") {
            serde_json::to_string_pretty(&config).unwrap()
        } else {
            config.to_string()
        };
        std::fs::write(root.join(".adlc/config.json"), text).unwrap();
        let output = model_doctor(&root);
        assert!(output.status.success(), "{label}: {output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        let notes: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("models: note:") && line.contains(marker))
            .collect();
        assert_eq!(notes.len(), usize::from(noted), "{label}\n{text}");
        if noted {
            assert!(notes[0].contains("Fix:"), "{}", notes[0]);
            assert!(notes[0].contains("models.families"), "{}", notes[0]);
        }
    }
}

#[cfg(unix)]
fn doctor_with_curl(label: &str, script: Option<&str>) -> Output {
    let root = scratch_repo(label);
    let curl = root.join("curl");
    if let Some(script) = script {
        evidence_support::write_executable(&curl, &format!("#!/bin/sh\n{script}\n"), 0o700);
    }
    support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("PATH", binary_dir())
        .env("ADLC_CURL", curl)
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("GH_CONFIG_DIR")
        .env_remove("ADLC_NEXT_BIN")
        .output()
        .unwrap()
}

/// Doctor reports the curl version and warns about a missing or old curl without failing.
#[cfg(unix)]
#[test]
fn doctor_checks_the_curl_version_without_failing() {
    // Each case: its name, the fake curl script, and the text the report shows and lacks.
    type Case<'a> = (&'a str, Option<String>, &'a [&'a str], &'a [&'a str]);
    let cases: [Case; 4] = [
        ("missing", None, &["warning", "curl", "ADLC_CURL"], &[]),
        (
            "old",
            Some("echo 'curl 7.53.1 test'".into()),
            &["warning", "7.53.1", "7.54.0"],
            &[],
        ),
        (
            "minimum",
            Some("echo 'curl 7.54.0 test'".into()),
            &["curl: 7.54.0"],
            &["warning"],
        ),
        (
            "current",
            Some("echo 'curl 8.7.1 test'".into()),
            &["curl: 8.7.1"],
            &[],
        ),
    ];
    for (case, script, shown, absent) in cases {
        let output = doctor_with_curl("doctor-curl", script.as_deref());
        assert!(output.status.success(), "{case}: {output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        for part in shown {
            assert!(text.contains(part), "{case}: {part}: {text}");
        }
        for part in absent {
            assert!(!text.contains(part), "{case}: {part}: {text}");
        }
    }
}
#[test]
fn doctor_installs_then_reports_ok() {
    let root = scratch_repo("doctor-install");
    set_up_opencode(&root);
    let r = doctor(&root, true, binary_dir());
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let plugin = root.join("config/opencode/plugins/adlc-next");
    assert_eq!(
        std::fs::read_to_string(plugin.join("index.ts")).unwrap(),
        adlc_core::doctor::OPENCODE_PLUGIN
    );
    assert_eq!(
        std::fs::read_to_string(plugin.join("undo.mjs")).unwrap(),
        adlc_core::doctor::OPENCODE_UNDO
    );
    assert_eq!(
        std::fs::read_to_string(plugin.join("lifecycle.mjs")).unwrap(),
        adlc_core::doctor::OPENCODE_LIFECYCLE
    );
    let package: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(plugin.join("package.json")).unwrap())
            .unwrap();
    assert_eq!(package["exports"]["."], "./index.ts");
    let r = doctor(&root, true, binary_dir());
    assert!(r.status.success());
    assert_eq!(
        String::from_utf8_lossy(&r.stdout).lines().last(),
        Some("OK")
    );
    std::fs::remove_file(plugin.join("lifecycle.mjs")).unwrap();
    let repaired = doctor(&root, true, binary_dir());
    assert!(repaired.status.success(), "{repaired:?}");
    assert_eq!(
        std::fs::read_to_string(plugin.join("lifecycle.mjs")).unwrap(),
        adlc_core::doctor::OPENCODE_LIFECYCLE
    );
}

#[test]
fn doctor_installs_and_updates_the_static_skill_files() {
    // Each row: the doctor line label, and the skill file relative to the adapters folder.
    let rows = [
        ("skill", "skills/adlc-next-report-issue/SKILL.md"),
        ("pr-artifact-skill", "skills/adlc-pr-artifact/SKILL.md"),
        (
            "pr-artifact-skill",
            "skills/adlc-pr-artifact/assets/starter.html",
        ),
    ];
    for (label, name) in rows {
        let root = scratch_repo("doctor-static-skill");
        set_up_opencode(&root);
        let skill = root.join("config").join("opencode").join(name);
        let run = |expected: &str, ok: bool| {
            let output = doctor(&root, true, binary_dir());
            assert!(output.status.success(), "{name}: {output:?}");
            let text = String::from_utf8_lossy(&output.stdout);
            let mut lines = text.lines();
            assert!(lines.any(|line| line.starts_with("plugin:")), "{text}");
            let expected_line = format!("{label}: {expected} ({})", skill.display());
            assert!(lines.any(|line| line == expected_line), "{name}: {text}");
            assert!(
                lines.any(|line| line.starts_with("signing: note:")),
                "{text}"
            );
            assert_eq!(text.lines().last() == Some("OK"), ok, "{name}: {text}");
        };
        run("installed", false);
        let source = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../adapters/opencode")
                .join(name),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), source, "{name}");
        if name == "skills/adlc-pr-artifact/SKILL.md" {
            let installed = std::fs::read_to_string(&skill).unwrap();
            let block = installed
                .split_once("<!-- diagram-rules:start -->\n")
                .and_then(|(_, rest)| rest.split_once("<!-- diagram-rules:end -->"))
                .map(|(block, _)| block)
                .expect("the installed skill marks the shared rules with both delimiters");
            assert_eq!(
                block.trim_end(),
                include_str!("../../../adlc-core/src/diagram_rules.md").trim_end()
            );
        }
        run("up to date", true);
        std::fs::write(&skill, "stale").unwrap();
        run("updated", false);
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), source, "{name}");
    }
}

#[test]
fn doctor_installs_and_updates_the_agents_skill_file() {
    let root = scratch_repo("doctor-agents-skill");
    set_up_opencode(&root);
    let skill = root.join(".agents/skills/adlc-next/SKILL.md");
    let run = |expected: &str, ok: bool| {
        let output = doctor(&root, true, binary_dir());
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        assert!(lines.any(|line| line.starts_with("plugin:")), "{text}");
        let expected_line = format!("adlc-next-skill: {expected} ({})", skill.display());
        assert!(lines.any(|line| line == expected_line), "{text}");
        assert_eq!(text.lines().last() == Some("OK"), ok, "{text}");
    };
    run("installed", false);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        adlc_core::doctor::NEXT_SKILL
    );
    run("up to date", true);
    std::fs::write(&skill, "stale").unwrap();
    run("updated", false);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        adlc_core::doctor::NEXT_SKILL
    );
}

#[test]
fn pr_artifact_skill_holds_the_shared_diagram_rules() {
    let skill = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../adapters/opencode/skills/adlc-pr-artifact/SKILL.md"),
    )
    .unwrap();
    let block = skill
        .split_once("<!-- diagram-rules:start -->\n")
        .and_then(|(_, rest)| rest.split_once("<!-- diagram-rules:end -->"))
        .map(|(block, _)| block)
        .expect("the skill marks the shared rules with both delimiters");
    assert_eq!(
        block.trim_end(),
        include_str!("../../../adlc-core/src/diagram_rules.md").trim_end()
    );
}

#[test]
fn doctor_does_not_install_the_report_skill_if_plugin_install_fails() {
    let root = scratch_repo("doctor-report-skill-blocked");
    set_up_opencode(&root);
    let config = root.join("config/opencode");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("plugins"), "not a directory").unwrap();
    let output = doctor(&root, true, binary_dir());
    assert!(!output.status.success(), "{output:?}");
    assert!(!config.join("skills").exists());
}

fn report_skill_source() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adapters/opencode/skills/adlc-next-report-issue/SKILL.md")
}

#[test]
fn report_skill_matches_the_tester_report_template() {
    let skill = std::fs::read_to_string(report_skill_source()).unwrap();
    let template = include_str!("../../../../.github/ISSUE_TEMPLATE/tester-report.md");
    assert!(skill.starts_with("---\nname: adlc-next-report-issue\n"));
    let prefix = template
        .lines()
        .find_map(|line| line.strip_prefix("title: "))
        .unwrap()
        .trim_matches('"');
    assert!(skill.contains(prefix), "{prefix}");
    let comment = template
        .lines()
        .find(|line| line.starts_with("<!--"))
        .unwrap();
    assert!(skill.contains(comment), "{comment}");
    let mut headings = skill.lines().filter(|line| line.starts_with("### "));
    for expected in template.lines().filter(|line| line.starts_with("### ")) {
        assert_eq!(headings.next(), Some(expected));
    }
    assert_eq!(headings.next(), Some("### Report bundle"));
}

#[test]
fn report_skill_uses_single_quoted_arguments_and_tilde_fences() {
    let skill = std::fs::read_to_string(report_skill_source()).unwrap();
    assert!(skill.contains("--title '<title>' --body-file '<file>'"));
    assert_eq!(skill.matches("~~~~text").count(), 2);
}

#[test]
fn doctor_warns_when_opencode_reads_an_override_folder() {
    let root = scratch_repo("doctor-override");
    set_up_opencode(&root);
    let reads = root.join("override");
    let installs = root.join("config").join("opencode");
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env("ADLC_NEXT_SETTINGS", settings_file(&root))
        .env_remove("USERPROFILE")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("OPENCODE_CONFIG_DIR", &reads)
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let warning = text
        .lines()
        .find(|line| line.starts_with("opencode: warning:"))
        .expect("config mismatch warning");
    for needle in [
        reads.to_str().unwrap(),
        installs.to_str().unwrap(),
        "OPENCODE_CONFIG_DIR",
        "OpenCode reads",
        "where doctor installs the plugin",
        "Unset",
    ] {
        assert!(warning.contains(needle), "{warning}");
    }
    assert!(installs.join("plugins/adlc-next/index.ts").is_file());
    assert!(!reads.exists());
}

#[test]
fn doctor_does_not_warn_when_override_matches_install_folder() {
    let root = scratch_repo("doctor-same-folder");
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env_remove("USERPROFILE")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("OPENCODE_CONFIG_DIR", root.join("config/opencode"))
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("opencode: warning:"));
}

#[test]
fn doctor_warns_when_opencode_reads_relative_xdg() {
    let root = scratch_repo("doctor-relative-xdg");
    set_up_opencode(&root);
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
        .env("ADLC_NEXT_SETTINGS", settings_file(&root))
        .env_remove("USERPROFILE")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env("XDG_CONFIG_HOME", "relative-config")
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let warning = text
        .lines()
        .find(|line| line.starts_with("opencode: warning:"))
        .expect("relative XDG warning");
    for needle in [
        Path::new("relative-config")
            .join("opencode")
            .to_str()
            .unwrap(),
        root.join(".config/opencode").to_str().unwrap(),
        "XDG_CONFIG_HOME",
    ] {
        assert!(warning.contains(needle), "{warning}");
    }
    assert!(
        root.join(".config/opencode/plugins/adlc-next/index.ts")
            .is_file()
    );
}
#[test]
fn doctor_updates_a_stale_plugin() {
    let root = scratch_repo("doctor-update");
    let plugin = root.join("config/opencode/plugins/adlc-next");
    std::fs::create_dir_all(&plugin).unwrap();
    for name in ["index.ts", "package.json"] {
        std::fs::write(plugin.join(name), "stale").unwrap();
    }
    let r = doctor(&root, true, binary_dir());
    assert!(r.status.success());
    assert!(String::from_utf8_lossy(&r.stdout).contains("updated"));
    assert_eq!(
        std::fs::read_to_string(plugin.join("index.ts")).unwrap(),
        adlc_core::doctor::OPENCODE_PLUGIN
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(plugin.join("package.json")).unwrap()
        )
        .is_ok()
    );
}
#[test]
fn doctor_runs_every_check_after_a_path_failure() {
    let root = scratch_repo("doctor-path-failure-continues");
    let r = doctor(&root, true, &root);
    assert_eq!(r.status.code(), Some(1));
    let text = String::from_utf8_lossy(&r.stdout);
    for prefix in ["curl:", "gh-auth:", "model builder:", "signing: note:"] {
        assert!(text.lines().any(|line| line.starts_with(prefix)), "{text}");
    }
    let last = text.lines().last().unwrap_or_default();
    assert!(
        last.starts_with("doctor: adlc-next is not on PATH."),
        "{text}"
    );
    assert!(!text.lines().any(|line| line == "OK"), "{text}");
}

#[cfg(windows)]
#[test]
fn doctor_falls_back_to_userprofile_when_home_is_unset() {
    let root = scratch_repo("doctor-userprofile");
    set_up_opencode(&root);
    let r = support::command()
        .arg("doctor")
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("ADLC_NEXT_SETTINGS")
        .env_remove("ADLC_NEXT_BIN")
        .env("USERPROFILE", &root)
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stdout));
    assert!(
        root.join(".config/opencode/plugins/adlc-next/index.ts")
            .is_file()
    );
}

#[test]
fn doctor_explains_how_to_fix_an_unsafe_config_folder() {
    let root = scratch_repo("doctor-unsafe-home");
    let r = support::command()
        .arg("doctor")
        .env("HOME", root.join("nested/../home"))
        .env_remove("USERPROFILE")
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(!r.status.success());
    let message = String::from_utf8_lossy(&r.stdout);
    assert!(
        message.contains("absolute") && message.contains("..") && message.contains("Set"),
        "{message}"
    );
    assert!(!root.join("nested").exists());
}

#[test]
fn doctor_installs_and_refreshes_the_settings_skill() {
    let root = scratch_repo("doctor-settings-skill");
    set_up_opencode(&root);
    let skill = root.join("config/opencode/skills/adlc-next-user-config/SKILL.md");
    let output = doctor(&root, true, binary_dir());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("settings-skill: installed"), "{text}");
    let installed = std::fs::read_to_string(&skill).unwrap();
    assert!(installed.starts_with(
        "---\nname: adlc-next-user-config\ndescription: Change your adlc-next personal settings"
    ));
    let quoted = BIN.replace('\'', "'\\''");
    assert!(
        installed.contains(&format!("'{quoted}' settings")),
        "{installed}"
    );
    for item in [
        "questions.select",
        "questions.ask",
        "apply.command",
        "<text>",
        "word for word",
    ] {
        assert!(installed.contains(item), "{installed}");
    }
    assert!(!installed.contains("pullRequest."));
    std::fs::write(&skill, "out of date").unwrap();
    let output = doctor(&root, true, binary_dir());
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("settings-skill: updated"));
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), installed);
}

#[test]
fn doctor_updates_and_reports_the_binary_pin() {
    let root = scratch_repo("doctor-binary-pin");
    set_up_opencode(&root);
    let pin = root.join("config/opencode/plugins/adlc-next/binary.json");
    std::fs::create_dir_all(pin.parent().unwrap()).unwrap();
    std::fs::write(&pin, r#""stale""#).unwrap();

    let output = doctor(&root, true, binary_dir());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert_binary_pin(&pin, Path::new(BIN), &text);

    let modified = pin.metadata().unwrap().modified().unwrap();
    let output = doctor(&root, true, binary_dir());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("plugin: up to date ("), "{text}");
    assert_eq!(text.lines().last(), Some("OK"));
    assert_eq!(pin.metadata().unwrap().modified().unwrap(), modified);
}

#[cfg(unix)]
#[test]
fn doctor_pins_the_symlink_that_selects_the_running_binary() {
    let root = scratch_repo("doctor-binary-link");
    set_up_opencode(&root);
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let link = bin.join("adlc-next");
    std::os::unix::fs::symlink(BIN, &link).unwrap();
    stub_opencode(&bin);

    let output = doctor(&root, true, &bin);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert_binary_pin(
        &root.join("config/opencode/plugins/adlc-next/binary.json"),
        &link,
        &text,
    );
}

#[cfg(unix)]
#[test]
fn doctor_pins_the_canonical_binary_when_path_selects_it_via_a_relative_entry() {
    let root = scratch_repo("doctor-relative-binary-path");
    set_up_opencode(&root);
    std::fs::create_dir(root.join("bin")).unwrap();
    std::os::unix::fs::symlink(BIN, root.join("bin/adlc-next")).unwrap();
    stub_opencode(&root.join("bin"));
    let output = support::command()
        .arg("doctor")
        .current_dir(&root)
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("ADLC_NEXT_SETTINGS", settings_file(&root))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("OPENCODE_CONFIG_DIR")
        .env("PATH", "bin")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains("binary: bin/adlc-next (doctor PATH)"),
        "{text}"
    );
    assert_binary_pin(
        &root.join("config/opencode/plugins/adlc-next/binary.json"),
        &Path::new(BIN).canonicalize().unwrap(),
        &text,
    );
}

#[cfg(unix)]
#[test]
fn doctor_pins_the_canonical_binary_before_reporting_a_different_binary_on_path() {
    let root = scratch_repo("doctor-different-binary");
    set_up_opencode(&root);
    let other = root.join(Path::new(BIN).file_name().unwrap());
    support::write_executable(&other, "#!/bin/sh\nexit 0\n", 0o700);
    stub_opencode(&root);
    let output = doctor(&root, true, &root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{text}");
    let running = Path::new(BIN).canonicalize().unwrap();
    assert_binary_pin(
        &root.join("config/opencode/plugins/adlc-next/binary.json"),
        &running,
        &text,
    );
    assert!(
        text.contains(&format!(
            "PATH selects {}, not {}. Put the running binary's folder first on PATH",
            other.display(),
            running.display()
        )),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_warns_when_a_plugin_binary_record_names_another_binary_than_path() {
    let root = adlc_conformance::target_scratch!("doctor-other-plugin-binary");
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    support::init_repo(&repo);
    // Doctor runs `--version` only for a binary outside the repository.
    let other = root.join("worktree/target/debug/adlc-next");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    support::write_executable(&other, "#!/bin/sh\necho 'adlc-next 0.0.1-other'\n", 0o700);
    let record = root.join(".claude/adlc-next/binary.json");
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, serde_json::to_string(&other).unwrap()).unwrap();
    let mut command = support::command();
    command
        .arg("doctor")
        .current_dir(&repo)
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("ADLC_NEXT_BIN")
        .env("PATH", binary_dir());
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let on_path = binary_dir().join(Path::new(BIN).file_name().unwrap());
    let own = support::command().arg("--version").output().unwrap();
    let own = String::from_utf8_lossy(&own.stdout);
    let warning = format!(
        "plugin-binary: warning: {} pins {} (adlc-next 0.0.1-other), not {} ({}), which doctor pins.",
        record.display(),
        other.display(),
        on_path.display(),
        own.trim()
    );
    assert!(
        text.lines().any(|line| line.starts_with(&warning)),
        "{warning}\n{text}"
    );

    std::fs::write(&record, serde_json::to_string(&on_path).unwrap()).unwrap();
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains("plugin-binary: warning:"), "{text}");
}

fn assert_binary_pin(pin: &Path, expected: &Path, text: &str) {
    let installed: String = serde_json::from_slice(&std::fs::read(pin).unwrap()).unwrap();
    assert_eq!(Path::new(&installed), expected);
    assert!(
        text.lines()
            .any(|line| line == format!("plugin-binary: {} (pinned)", expected.display())),
        "{text}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn doctor_notes_that_macos_desktop_path_misses_the_running_binary() {
    let root = scratch_repo("doctor-desktop-path");
    set_up_opencode(&root);
    let output = doctor(&root, true, binary_dir());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(
        text.lines().any(|line| line
            == "opencode-path: pinned; the default macOS desktop PATH (/usr/bin:/bin:/usr/sbin:/sbin) would not find this adlc-next"),
        "{text}"
    );
}

#[test]
fn doctor_reports_an_origin_that_refuses_refs_adlc_pushes() {
    use evidence_support::git;
    let root = scratch_repo("doctor-publication-probe");
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    git(&root, &["add", "base.txt"]);
    git(&root, &["commit", "--quiet", "--no-gpg-sign", "-m", "base"]);
    let remote = root.join(".git/remote.git");
    git(
        &root,
        &["init", "--quiet", "--bare", remote.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    git(
        &remote,
        &["config", "--add", "receive.hideRefs", "refs/heads/adlc/"],
    );
    let output = model_doctor(&root);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let row = text
        .lines()
        .find(|line| {
            line.starts_with(
                "publication: missing: Origin refused a probe push to refs/adlc/probe/",
            )
        })
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        row.contains("Fix: Make origin accept pushes to refs/adlc/* or to the branch mirror refs/heads/adlc/*"),
        "{row}"
    );
    assert!(
        row.contains("Origin also refused the branch mirror probe refs/heads/adlc/probe/"),
        "{row}"
    );
    assert!(
        text.find(row).unwrap() < text.find("\nsigning: note:").unwrap(),
        "{text}"
    );
    let first = text.lines().next().unwrap_or_default();
    assert!(
        first.starts_with(
            "remote: missing: this remote cannot hold a run. Origin refused a probe push to refs/adlc/probe/"
        ),
        "the first line says that a run cannot publish here: {text}"
    );
    assert!(
        first.contains("So adlc-next start refuses here with publication-refused. Fix: Make origin accept pushes to refs/adlc/* or to the branch mirror refs/heads/adlc/*"),
        "{first}"
    );
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("remote:"))
            .count(),
        1,
        "{text}"
    );

    // Only refs/adlc/* refused: the branch mirror holds the run.
    git(&remote, &["config", "--unset-all", "receive.hideRefs"]);
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.lines().any(|line| line.starts_with(
            "publication: ok (branch mirror refs/heads/adlc/*; origin refused refs/adlc/*). Keep adlc/** out of push-triggered workflows"
        )),
        "{text}"
    );
    assert!(
        !text.lines().any(|line| line.starts_with("remote:")),
        "{text}"
    );
    assert!(
        !text.lines().any(|line| line.starts_with("run-branch:")),
        "{text}"
    );
    assert_eq!(
        git(&remote, &["for-each-ref", "refs/heads/adlc/"]),
        "",
        "the mirror probe leaves no branch on origin"
    );

    // A branch under adlc/ no longer blocks doctor: start renames one that clashes.
    let previous = git(&root, &["branch", "--show-current"]);
    git(&root, &["switch", "--quiet", "-c", "adlc/work"]);
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        !text.lines().any(|line| line.starts_with("run-branch:")),
        "{text}"
    );
    git(&root, &["switch", "--quiet", &previous]);

    // The owner turned the branch mirror off: the remote cannot hold a run.
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"publication":{"branchMirror":false}}"#,
    )
    .unwrap();
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next().unwrap_or_default();
    assert!(
        first.starts_with("remote: missing: this remote cannot hold a run.")
            && first.ends_with(
                "Or allow the branch mirror refs/heads/adlc/*: remove publication.branchMirror from .adlc/config.json or set it to true."
            ),
        "{text}"
    );
    std::fs::remove_file(root.join(".adlc/config.json")).unwrap();

    git(&remote, &["config", "--unset-all", "receive.hideRefs"]);
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\npublication: ok\n"), "{text}");
    assert!(
        !text.lines().any(|line| line.starts_with("remote:")),
        "an origin that accepts the probe gets no remote line: {text}"
    );
    assert_eq!(
        git(&remote, &["for-each-ref", "refs/adlc/"]),
        "",
        "the probe leaves no ref on origin"
    );
}

#[test]
fn doctor_without_origin_warns_after_the_publication_line_and_names_the_git_version() {
    let root = scratch_repo("doctor-no-origin-warning");
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("\npublication: ok (no origin; runs stay local)\norigin: warning: this clone has no remote named origin, so a run cannot publish its evidence and the pull request step refuses. Fix: git remote add origin <url of the GitHub repository>, then git fetch origin and git remote set-head origin --auto\n"),
        "{text}"
    );
    // The test machine's git is 2.39 or later, as the core needs.
    let git = line_with(&text, "git:");
    assert!(
        git.strip_prefix("git: ")
            .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit())),
        "{text}"
    );
    assert!(!text.contains("\nrepository: skipped"), "{text}");
}

#[test]
fn doctor_outside_a_repository_says_that_it_skipped_the_repository_checks() {
    let root = support::tool_dir("doctor-outside-skipped");
    let output = support::command()
        .arg("doctor")
        .current_dir(&root.path)
        .env("HOME", &root.path)
        .env("USERPROFILE", &root.path)
        .env("XDG_CONFIG_HOME", root.path.join("config"))
        .env("PATH", binary_dir())
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_API_URL")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("repository:"))
            .collect::<Vec<_>>(),
        [adlc_core::doctor::OUTSIDE_REPOSITORY_LINE],
        "{text}"
    );
    assert!(!text.contains("\npublication:"), "{text}");
}

/// A loopback GitHub API. `Some(status)` answers each request with that status;
/// `None` reads the request and never answers.
fn github_api(status: Option<u16>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    github_api_answering(status, r#"{"full_name":"acme/widget"}"#)
}

/// [`github_api`] that answers with `body`.
fn github_api_answering(
    status: Option<u16>,
    body: &'static str,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                lines.push(line.trim_end().to_owned());
            }
            record.lock().unwrap().extend(lines);
            match status {
                Some(code) => {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {code} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
                None => std::thread::sleep(std::time::Duration::from_secs(60)),
            }
        }
    });
    (url, seen)
}

/// A folder outside the checkout that links the named system programs.
#[cfg(unix)]
fn tools(label: &str, programs: &[&str]) -> adlc_conformance::fixture::Scratch {
    let dir = support::tool_dir(label);
    for program in programs {
        let found = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join(program))
            .find(|path| path.is_file())
            .unwrap_or_else(|| panic!("{program} is not on PATH"));
        std::os::unix::fs::symlink(found, dir.path.join(program)).unwrap();
    }
    dir
}

/// Doctor in `repo`, with an isolated home and GitHub settings, plus `envs`.
fn repo_doctor(repo: &Path, path: &std::ffi::OsStr, envs: &[(&str, &std::ffi::OsStr)]) -> Output {
    // The home folder itself does not exist yet, as before.
    let outer = adlc_conformance::target_scratch!("doctor-home");
    let home = outer.join("home");
    let mut command = support::command();
    command
        .arg("doctor")
        .current_dir(repo)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("PATH", path)
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1");
    for name in [
        "USERPROFILE",
        "OPENCODE_CONFIG_DIR",
        "GH_CONFIG_DIR",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GITHUB_API_URL",
        "GITHUB_REPOSITORY",
        "ADLC_NEXT_GH",
        "ADLC_NEXT_BIN",
    ] {
        command.env_remove(name);
    }
    for (name, value) in envs {
        command.env(name, value);
    }
    command.output().unwrap()
}

/// A repository whose origin is a local bare repository, bound to `acme/widget`
/// through `GITHUB_REPOSITORY`, as the core binds a local origin.
/// A repository and its bare origin. Both folders are removed when the values drop.
fn bound_repo(
    label: &str,
) -> (
    adlc_conformance::fixture::Scratch,
    adlc_conformance::fixture::Scratch,
) {
    use evidence_support::git;
    let root = scratch_repo(label);
    let remote = adlc_conformance::target_scratch!(&format!("{label}-origin"));
    git(
        &root,
        &["init", "--quiet", "--bare", remote.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    (root, remote)
}

fn line_with<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix} line in:\n{text}"))
}

#[cfg(unix)]
#[test]
fn doctor_reads_the_repository_with_a_token_that_cannot_read_the_user() {
    let (root, _origin) = bound_repo("doctor-github-read");
    let tools = tools("doctor-github-read-tools", &["git", "curl"]);
    let path = std::env::join_paths([binary_dir(), tools.path.as_path()]).unwrap();
    let token = ["synthetic", "read", &std::process::id().to_string()].join("-");
    // The stub answers every path, so /user would pass too; the request list shows
    // that doctor reads the repository, not the signed-in user.
    let (url, seen) = github_api(Some(200));
    let output = repo_doctor(
        &root,
        &path,
        &[
            ("GH_TOKEN", token.as_ref()),
            ("GITHUB_API_URL", url.as_ref()),
            ("GITHUB_REPOSITORY", "acme/widget".as_ref()),
        ],
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert_eq!(
        line_with(&text, "gh-auth:"),
        "gh-auth: ok (reads acme/widget)"
    );
    assert!(!text.contains(&token), "{text}");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.first().map(String::as_str),
        Some("GET /repos/acme/widget HTTP/1.1")
    );
    assert!(
        seen.iter()
            .any(|line| line == &format!("Authorization: Bearer {token}")),
        "{seen:?}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_names_a_token_that_github_refuses_or_that_cannot_read_the_repository() {
    let (root, _origin) = bound_repo("doctor-github-refused");
    let tools = tools("doctor-github-refused-tools", &["git", "curl"]);
    let path = std::env::join_paths([binary_dir(), tools.path.as_path()]).unwrap();
    let token = ["synthetic", "refused", &std::process::id().to_string()].join("-");
    for (status, expected) in [
        (
            404,
            "gh-auth: missing: the token cannot read acme/widget (HTTP 404). Fix: use a token with read access to acme/widget, in GH_TOKEN or through gh auth login",
        ),
        (
            403,
            "gh-auth: missing: the token cannot read acme/widget (HTTP 403). Fix: use a token with read access to acme/widget, in GH_TOKEN or through gh auth login",
        ),
        (
            401,
            "gh-auth: missing: GitHub refused the token (HTTP 401). Fix: renew the token in GH_TOKEN or GITHUB_TOKEN, or run gh auth login",
        ),
    ] {
        let (url, _) = github_api(Some(status));
        let output = repo_doctor(
            &root,
            &path,
            &[
                ("GITHUB_TOKEN", token.as_ref()),
                ("GITHUB_API_URL", url.as_ref()),
                ("GITHUB_REPOSITORY", "acme/widget".as_ref()),
            ],
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        assert_eq!(line_with(&text, "gh-auth:"), expected);
        assert!(!text.contains(&token), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn doctor_names_missing_gh_a_gh_without_login_and_a_stalled_gh() {
    use std::time::{Duration, Instant};
    let (root, _origin) = bound_repo("doctor-gh-causes");
    let tools = tools("doctor-gh-causes-tools", &["git"]);
    let path = std::env::join_paths([binary_dir(), tools.path.as_path()]).unwrap();
    let output = repo_doctor(
        &root,
        &path,
        &[("GITHUB_REPOSITORY", "acme/widget".as_ref())],
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert_eq!(
        line_with(&text, "gh-auth:"),
        "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh is not on PATH. Fix: install gh and run gh auth login, or set GH_TOKEN to a token that can read the repository"
    );

    // A local origin without GITHUB_API_URL names no GitHub repository, so doctor
    // looks for a github.com token only.
    let gh = support::tool_dir("doctor-gh-no-login");
    support::write_executable(&gh.path.join("gh"), "#!/bin/sh\nexit 1\n", 0o700);
    let path =
        std::env::join_paths([binary_dir(), tools.path.as_path(), gh.path.as_path()]).unwrap();
    let output = repo_doctor(&root, &path, &[]);
    let text = String::from_utf8_lossy(&output.stdout);
    let line = line_with(&text, "gh-auth:");
    assert!(
        line.starts_with(
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com ("
        ),
        "{line}"
    );
    assert!(
        line.contains("$XDG_CONFIG_HOME/gh") && line.contains("Fix: gh auth login"),
        "{line}"
    );

    let stalled = support::tool_dir("doctor-gh-stall");
    // exec leaves no sleeping child after doctor stops gh.
    support::write_executable(
        &stalled.path.join("gh"),
        "#!/bin/sh\nexec /bin/sleep 60\n",
        0o700,
    );
    let path =
        std::env::join_paths([binary_dir(), tools.path.as_path(), stalled.path.as_path()]).unwrap();
    let start = Instant::now();
    let output = repo_doctor(&root, &path, &[]);
    let elapsed = start.elapsed();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(elapsed >= Duration::from_secs(3), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(30), "{elapsed:?}");
    assert_eq!(
        line_with(&text, "gh-auth:"),
        "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh auth token did not answer within 3 seconds. Fix: check gh with gh auth status, or set GH_TOKEN"
    );
}

#[cfg(unix)]
#[test]
fn doctor_refreshes_only_an_opencode_that_is_set_up() {
    const NOTE: &str = "opencode: note: opencode is not on PATH. The plugin works only after OpenCode is installed. Fix: install OpenCode, or ignore this line when you use the core through its CLI only.";
    let root = scratch_repo("doctor-no-opencode");
    // A PATH folder that holds the binary under test and no `opencode`.
    let bare = root.join("bare");
    std::fs::create_dir(&bare).unwrap();
    std::os::unix::fs::symlink(BIN, bare.join("adlc-next")).unwrap();
    let plugin = root.join("config/opencode/plugins/adlc-next/index.ts");

    // Doctor sets up no harness, even when opencode is on PATH.
    for path in [&bare, binary_dir()] {
        let output = doctor(&root, true, path);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        let line = line_with(&text, "plugin:");
        assert!(line.starts_with("plugin: not set up"), "{text}");
        assert!(line.contains("Fix: run adlc-next setup opencode"), "{text}");
        assert!(!text.contains("opencode: note:"), "{text}");
        assert!(!root.join("config/opencode").exists(), "{text}");
        assert!(!text.lines().any(|line| line.starts_with("eval")), "{text}");
    }

    // Set up, with opencode on PATH: doctor installs the plugin and prints no note.
    set_up_opencode(&root);
    let output = doctor(&root, true, binary_dir());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("opencode: note:"), "{text}");
    assert!(plugin.is_file(), "{text}");

    // An installed plugin keeps its refresh when opencode later leaves PATH.
    std::fs::write(&plugin, "stale").unwrap();
    let output = doctor(&root, true, &bare);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.lines().any(|line| line == NOTE), "{text}");
    assert_ne!(std::fs::read_to_string(&plugin).unwrap(), "stale");
}

#[cfg(unix)]
#[test]
fn doctor_checks_the_eval_config_key_and_ssh_keygen() {
    let root = scratch_repo("doctor-eval");
    // A dedicated folder outside the clone, as an eval process needs.
    let outer = adlc_conformance::fixture::outside_git_scratch("doctor-eval-config");
    let folder = outer.join("eval");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let config = folder.join("config.json");
    // git only: no ssh-keygen on this PATH.
    let tools = tools("doctor-eval-tools", &["git"]);
    let path = std::env::join_paths([binary_dir(), tools.path.as_path()]).unwrap();
    let run = |value: serde_json::Value| {
        std::fs::write(&config, value.to_string()).unwrap();
        let output = repo_doctor(&root, &path, &[("ADLC_NEXT_EVAL", config.as_ref())]);
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{text}");
        let line = line_with(&text, "eval:").to_owned();
        assert!(
            text.find(&line).unwrap() < text.find("\nsigning: note:").unwrap(),
            "{text}"
        );
        line
    };

    assert_eq!(
        run(serde_json::json!({"schema":"adlc.eval/1"})),
        format!("eval: ok ({}; no signing key)", config.display())
    );

    let line = run(serde_json::json!({"schema":"adlc.eval/2"}));
    assert!(
        line.starts_with("eval: missing: Use schema adlc.eval/1. Fix: Fix ADLC_NEXT_EVAL"),
        "{line}"
    );

    let key = folder.join("eval_key");
    let fix =
        "Fix: Fix signing.key in the eval config to name an absolute path to a regular key file";
    let line = run(serde_json::json!({"schema":"adlc.eval/1","signing":{"key":key}}));
    assert_eq!(
        line.split(" Fix: ").next().unwrap(),
        format!(
            "eval: missing: The eval key {} does not exist. Eval config and key must be absolute paths to regular files, not symlinks.",
            key.display()
        ),
        "{line}"
    );
    assert!(line.contains(fix), "{line}");

    let line = run(serde_json::json!({"schema":"adlc.eval/1","signing":{"key":"eval_key"}}));
    assert!(
        line.starts_with("eval: missing: The eval key eval_key is not an absolute path."),
        "{line}"
    );
    assert!(line.contains(fix), "{line}");

    let target = folder.join("eval_key_target");
    std::fs::write(&target, "synthetic key file\n").unwrap();
    let link = folder.join("eval_key_link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let line = run(serde_json::json!({"schema":"adlc.eval/1","signing":{"key":link}}));
    assert!(
        line.starts_with(&format!(
            "eval: missing: The eval key {} is a symlink.",
            link.display()
        )),
        "{line}"
    );
    assert!(line.contains(fix), "{line}");

    let line = run(serde_json::json!({"schema":"adlc.eval/1","signing":{"key":folder}}));
    assert!(
        line.starts_with(&format!(
            "eval: missing: The eval key {} is a folder, not a regular file.",
            folder.display()
        )),
        "{line}"
    );
    assert!(line.contains(fix), "{line}");

    std::fs::write(&key, "synthetic key file\n").unwrap();
    let line = run(serde_json::json!({"schema":"adlc.eval/1","signing":{"key":key}}));
    assert!(line.starts_with("eval: missing:"), "{line}");
    assert!(line.contains("ssh-keygen"), "{line}");

    // Outside a repository doctor cannot bind the config to a clone.
    let output = doctor(&root, true, binary_dir());
    assert!(output.status.success());
    let mut command = support::command();
    let outside = command
        .arg("doctor")
        .current_dir(&folder)
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("PATH", binary_dir())
        .env("ADLC_NEXT_EVAL", &config)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&outside.stdout);
    assert!(outside.status.success(), "{text}");
    assert!(
        line_with(&text, "eval:").starts_with(
            "eval: missing: ADLC_NEXT_EVAL is set, but doctor runs outside a repository"
        ),
        "{text}"
    );
}

#[test]
fn doctor_outside_a_repository_checks_only_for_a_token() {
    let root = support::tool_dir("doctor-outside-token");
    let token = ["synthetic", "outside"].join("-");
    let output = support::command()
        .arg("doctor")
        .current_dir(&root.path)
        .env("HOME", &root.path)
        .env("USERPROFILE", &root.path)
        .env("XDG_CONFIG_HOME", root.path.join("config"))
        .env("PATH", binary_dir())
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GITHUB_API_URL")
        .env("GH_TOKEN", &token)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert_eq!(
        line_with(&text, "gh-auth:"),
        "gh-auth: ok (token found; outside a repository, so doctor read no repository)"
    );
    assert!(!text.contains(&token), "{text}");
}

#[test]
fn doctor_checks_the_claude_code_hooks_only_when_settings_name_adlc_next() {
    let root = support::tool_dir("doctor-cc-settings");
    let run = || {
        let output = support::command()
            .arg("doctor")
            .current_dir(&root.path)
            .env("HOME", &root.path)
            .env("USERPROFILE", &root.path)
            .env("XDG_CONFIG_HOME", root.path.join("config"))
            // A folder for a stand-in node, so doctor finds the program the hook command runs.
            .env(
                "PATH",
                std::env::join_paths([binary_dir().to_path_buf(), root.path.join("node-bin")])
                    .unwrap(),
            )
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let text = run();
    assert!(
        line_with(&text, "claude-code-hooks:").starts_with("claude-code-hooks: not installed."),
        "{text}"
    );
    assert!(
        line_with(&text, "claude-code-hooks:")
            .contains("a person runs adlc-next setup claude-code"),
        "{text}"
    );
    let settings = root.path.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let only_guard = r#"{"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]}]}}"#;
    std::fs::write(&settings, only_guard).unwrap();
    let text = run();
    assert!(
        line_with(&text, "claude-code-hooks:")
            .starts_with("claude-code-hooks: missing: SessionStart, PostToolUse, Stop in "),
        "{text}"
    );
    std::fs::write(
        &settings,
        include_str!("../../../../adapters/claude-code/settings.json"),
    )
    .unwrap();
    // The settings name a hook file that is not installed, so node fails and every call passes.
    let text = run();
    assert!(
        line_with(&text, "claude-code-hooks:")
            .starts_with("claude-code-hooks: not active: SessionStart: the hook file "),
        "{text}"
    );
    let hook_file = root.path.join(".claude/adlc-next/hook.mjs");
    std::fs::create_dir_all(hook_file.parent().unwrap()).unwrap();
    std::fs::write(
        &hook_file,
        include_str!("../../../../adapters/claude-code/hook.mjs"),
    )
    .unwrap();
    // Without node on PATH the hook cannot run, so every call passes.
    let text = run();
    assert!(
        line_with(&text, "claude-code-hooks:").contains("no PATH folder holds node"),
        "{text}"
    );
    let node = root
        .path
        .join("node-bin")
        .join(if cfg!(windows) { "node.exe" } else { "node" });
    std::fs::create_dir_all(node.parent().unwrap()).unwrap();
    std::fs::write(&node, "").unwrap();
    let text = run();
    assert!(
        line_with(&text, "claude-code-hooks:").starts_with("claude-code-hooks: ok ("),
        "{text}"
    );
    // One setting turns every hook off, whatever the hooks say.
    let mut disabled: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../adapters/claude-code/settings.json"
    ))
    .unwrap();
    disabled["disableAllHooks"] = serde_json::Value::Bool(true);
    std::fs::write(&settings, disabled.to_string()).unwrap();
    let text = run();
    assert!(
        line_with(&text, "claude-code-hooks:")
            .starts_with("claude-code-hooks: not active: disableAllHooks is true in "),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_names_a_plain_signing_key_and_recommends_a_touch_key() {
    let root = scratch_repo("doctor-plain-signing-key");
    // A throwaway key, made for this test only.
    let outer = adlc_conformance::target_scratch!("doctor-keys");
    let folder = outer.join("keys");
    std::fs::create_dir_all(&folder).unwrap();
    let key = folder.join("throwaway");
    let Some(made) = adlc_conformance::test_env::ssh_keygen(
        "doctor_names_a_plain_signing_key_and_recommends_a_touch_key",
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "throwaway", "-f"])
            .arg(&key),
    ) else {
        return;
    };
    assert!(made.status.success(), "{made:?}");
    let public = key.with_extension("pub");
    for (name, value) in [
        ("user.signingkey", public.to_str().unwrap()),
        ("gpg.format", "ssh"),
    ] {
        let status = adlc_conformance::test_env::git()
            .args(["config", "--local", name, value])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let tools = tools("doctor-plain-signing-key-tools", &["git"]);
    let path = std::env::join_paths([binary_dir(), tools.path.as_path()]).unwrap();
    let output = repo_doctor(&root, &path, &[]);
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{text}");
    assert!(text.lines().any(|line| line == "git-signing: ok"), "{text}");
    let note = line_with(&text, "signing: note:");
    assert!(
        note.starts_with(adlc_core::doctor::SIGNING_KEY_NOTE),
        "{note}"
    );
    assert!(
        note.contains(&format!(
            "Git signs with {} (ssh-ed25519)",
            public.display()
        )),
        "{note}"
    );
    assert!(
        note.contains("doctor cannot tell whether it needs a touch or a passphrase"),
        "{note}"
    );
    assert!(
        note.contains("Use a signing key that needs a touch"),
        "{note}"
    );
    assert!(note.ends_with("See docs/signing-keys.md."), "{note}");
    // The note names the public key file only, never key material.
    let material = std::fs::read_to_string(&public).unwrap();
    let material = material.split_whitespace().nth(1).unwrap();
    assert!(!text.contains(material), "{text}");
}

#[test]
fn doctor_shows_the_human_gate_table_only_with_a_section() {
    let root = scratch_repo("doctor-decision-table");
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains("\nhuman-gate"), "{text}");
    let worktrees = text.find("\nworktrees: none made by adlc-next\n").unwrap();
    assert!(worktrees < text.find("\nsigning: note:").unwrap(), "{text}");

    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::create_dir_all(root.join("policy")).unwrap();
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"policy":"policy/org.json","humanGates":{"level":"standard","floorPaths":["deploy/**"]}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("policy/org.json"),
        r#"{"humanGates":{"gates":{"handover":"person"}}}"#,
    )
    .unwrap();
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    for line in [
        "human-gates: level standard (repository), max autonomous (default); the rules settle policy gates and a person settles the others\n",
        "human-gate questions: policy; decider rules; source repository\n",
        "human-gate planApproval.sensitive-code: person; decider person; source default\n",
        "human-gate handover: person; decider person; source organisation\n",
        "human-gate trustRoot: person; decider person; source default\n",
        "human-gate policyChange: person; decider person; source fixed\n",
        "human-gates floorPaths: deploy/**\n",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(
        text.find("human-gates:").unwrap() < text.find("\nsigning: note:").unwrap(),
        "{text}"
    );

    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"humanGates":{"levels":"strict"}}"#,
    )
    .unwrap();
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("human-gates: missing: ") && text.contains("unknown key humanGates.levels"),
        "{text}"
    );

    // The working config and repository files determine the optional setup notes.
    type SetupCase<'a> = (&'a [&'a str], bool, Option<&'a str>, Option<&'a str>, bool);
    let cases: &[SetupCase<'_>] = &[
        (&[], false, None, None, false),
        (
            &["json"],
            false,
            None,
            Some(".adlc/critical-routes.json"),
            false,
        ),
        (
            &["md"],
            false,
            Some("{}"),
            Some(".adlc/critical-routes.md"),
            false,
        ),
        (
            &["json", "md"],
            true,
            Some(r#"{"signals":{"sensitive-code":{"paths":[]}}}"#),
            Some(".adlc/critical-routes.json, .adlc/critical-routes.md"),
            true,
        ),
        (
            &["json"],
            false,
            Some(r#"{"signals":{"sensitive-code":{"paths":["src/auth/**"]}}}"#),
            None,
            false,
        ),
        (&[], true, None, None, true),
        (&[], true, Some(r#"{"packs":{"use":[]}}"#), None, true),
        (
            &[],
            true,
            Some(
                r#"{"packs":{"use":["storybook"],"storybook":{"build":"npm run build-storybook"}}}"#,
            ),
            None,
            false,
        ),
        (&["json"], true, Some("not json"), None, false),
        (
            &["md"],
            false,
            Some(r#"{"signals":{"sensitive-code":{"paths":"invalid"}}}"#),
            None,
            false,
        ),
    ];
    for (routes, storybook, config, expected_routes, expected_storybook) in cases {
        for ext in ["json", "md"] {
            let path = root.join(format!(".adlc/critical-routes.{ext}"));
            if path.exists() {
                std::fs::remove_file(path).unwrap();
            }
        }
        let storybook_dir = root.join(".storybook");
        if storybook_dir.exists() {
            std::fs::remove_dir_all(&storybook_dir).unwrap();
        }
        for ext in *routes {
            std::fs::write(root.join(format!(".adlc/critical-routes.{ext}")), "fixture").unwrap();
        }
        if *storybook {
            std::fs::create_dir(&storybook_dir).unwrap();
        }
        let config_file = root.join(".adlc/config.json");
        if let Some(config) = config {
            std::fs::write(&config_file, config).unwrap();
        } else if config_file.exists() {
            std::fs::remove_file(&config_file).unwrap();
        }
        let output = model_doctor(&root);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        let route_lines: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("sensitive-code: note:"))
            .collect();
        match expected_routes {
            Some(paths) => assert_eq!(
                route_lines,
                [format!(
                    "sensitive-code: note: doctor found {paths}, but signals.sensitive-code.paths is empty. Review the routes and add the sensitive path globs to .adlc/config.json."
                )]
            ),
            None => assert!(route_lines.is_empty(), "{text}"),
        }
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with(
                    "storybook: note: .storybook/ exists, but no `storybook` practice is set up."
                ))
                .count(),
            usize::from(*expected_storybook),
            "{text}"
        );
        // A config that still names the removed built-in pack gets the migration notice.
        let moved = config.is_some_and(|config| config.contains("\"storybook\""));
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("storybook: warning:")
                    && line.contains("not a built-in rule pack any more")
                    && line.contains("adlc-next init --apply-proposals"))
                .count(),
            usize::from(moved),
            "{text}"
        );
    }
}

#[test]
fn doctor_says_only_the_tool_sends_a_proxy_answer_where_the_repository_allows_one() {
    let root = scratch_repo("doctor-proxy-answers");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    let note = adlc_core::doctor::PROXY_ANSWERS_NOTE;
    for (gates, shown) in [
        (r#"{"level":"standard"}"#, false),
        (r#"{"proxyAnswers":"off"}"#, false),
        (r#"{"proxyAnswers":"allowed"}"#, true),
    ] {
        std::fs::write(
            root.join(".adlc/config.json"),
            format!(r#"{{"humanGates":{gates}}}"#),
        )
        .unwrap();
        let output = model_doctor(&root);
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(text.contains(note), shown, "{gates}: {text}");
        assert_eq!(
            text.contains("human-gates proxyAnswers: allowed\n"),
            shown,
            "{gates}: {text}"
        );
    }
}

#[test]
fn doctor_names_obsolete_re_freeze_keys_and_the_config_still_parses() {
    let root = scratch_repo("doctor-obsolete-gates");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    for (gates, line) in [
        (
            r#"{"promptRefreeze":"allowed"}"#,
            "human-gates obsolete: humanGates.promptRefreeze (repository) changes nothing; remove it\n",
        ),
        (
            r#"{"gates":{"refreeze":"person"}}"#,
            "human-gates obsolete: humanGates.gates.refreeze (repository) changes nothing; remove it\n",
        ),
    ] {
        std::fs::write(
            root.join(".adlc/config.json"),
            format!(r#"{{"humanGates":{gates}}}"#),
        )
        .unwrap();
        let output = model_doctor(&root);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains(line), "{gates}: {text}");
        assert!(!text.contains("human-gates: missing"), "{gates}: {text}");
    }
}

#[test]
fn doctor_reads_proxy_answers_from_the_default_branch_and_not_the_working_tree() {
    let repo = scratch_repo("doctor-proxy-answers-base");
    let home = support::tool_dir("doctor-proxy-answers-base-home");
    let run = || {
        let mut command = support::command();
        command
            .arg("doctor")
            .current_dir(&repo.path)
            .env("HOME", &home.path)
            .env_remove("USERPROFILE")
            .env("XDG_CONFIG_HOME", home.path.join("config"));
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    };
    let base = "refs/remotes/origin/master";
    // Missing: the base does not set the key.
    commit_config(&repo, r#"{"signing":{"mode":"unsigned"}}"#);
    assert_eq!(
        line_with(&run(), "proxy-answers:"),
        format!("proxy-answers: off on {base}")
    );
    // A working tree that allows proxy answers does not change the base line.
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"proxyAnswers":"allowed"}}"#,
    )
    .unwrap();
    assert_eq!(
        line_with(&run(), "proxy-answers:"),
        format!("proxy-answers: off on {base}")
    );
    // Off: the line says off and suggests nothing.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"proxyAnswers":"off"}}"#,
    );
    let text = run();
    let line = line_with(&text, "proxy-answers:");
    assert_eq!(line, format!("proxy-answers: off on {base}"));
    assert!(!line.contains("Fix:"), "{line}");
    assert_eq!(text.matches("proxy-answers:").count(), 1, "{text}");
    // Allowed: the line says that a proxy answer never approves.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"proxyAnswers":"allowed"}}"#,
    );
    assert_eq!(
        line_with(&run(), "proxy-answers:"),
        format!(
            "proxy-answers: allowed on {base}; a proxy answer never approves, stops, grants, waives or delegates"
        )
    );
    // A config error in the setting is a config error, not off.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"proxyAnswers":"sometimes"}}"#,
    );
    let line = line_with(&run(), "proxy-answers:").to_string();
    assert!(
        line.starts_with(&format!("proxy-answers: config error on {base}: ")),
        "{line}"
    );
    assert!(line.contains("proxyAnswers"), "{line}");
    assert!(line.contains(" Fix: "), "{line}");
    assert!(!line.contains("proxy-answers: off"), "{line}");
}

#[test]
fn doctor_reads_chat_approval_from_the_default_branch_as_the_core_does() {
    let repo = scratch_repo("doctor-chat-approval-base");
    let home = support::tool_dir("doctor-chat-approval-base-home");
    let run = |cloud: bool| {
        let mut command = support::command();
        command
            .arg("doctor")
            .current_dir(&repo.path)
            .env("HOME", &home.path)
            .env_remove("USERPROFILE")
            .env_remove("CLAUDE_CODE_REMOTE")
            .env("XDG_CONFIG_HOME", home.path.join("config"));
        if cloud {
            command
                .env("CLAUDECODE", "1")
                .env("CLAUDE_CODE_REMOTE", "true");
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    };
    let base = "refs/remotes/origin/master";
    let off = format!("chat-approval: off on {base}");
    let allowed = format!("chat-approval: allowed on {base}");
    // Missing: the base does not set the key, so chat approval is on.
    commit_config(&repo, r#"{"signing":{"mode":"unsigned"}}"#);
    assert_eq!(line_with(&run(false), "chat-approval:"), allowed);
    // A working tree that turns chat approvals off does not change the base line.
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off"}}"#,
    )
    .unwrap();
    assert_eq!(line_with(&run(false), "chat-approval:"), allowed);
    // Off: the line says off and suggests nothing.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off"}}"#,
    );
    let text = run(false);
    assert_eq!(line_with(&text, "chat-approval:"), off);
    assert_eq!(text.matches("\nchat-approval:").count(), 1, "{text}");
    // Allowed.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"allowed"}}"#,
    );
    let text = run(false);
    assert_eq!(
        line_with(&text, "chat-approval:"),
        format!("chat-approval: allowed on {base}")
    );
    assert_eq!(text.matches("\nchat-approval:").count(), 1, "{text}");
    // In a cloud session the one line tells the owner how to approve.
    let text = run(true);
    assert!(
        line_with(&text, "chat-approval:").starts_with(&format!(
            "chat-approval: ok (humanGates.chatApproval on {base} allows it"
        )),
        "{text}"
    );
    assert_eq!(text.matches("\nchat-approval:").count(), 1, "{text}");
    // Allowed, but a stricter setting makes the core refuse it: the line names the setting.
    for (stricter, named) in [
        (
            r#""remoteApproval":"required""#,
            "humanGates.remoteApproval is",
        ),
        // A required countersignature makes remote approvals required too (§12).
        (
            r#""ownerCountersign":"required""#,
            "humanGates.remoteApproval and humanGates.ownerCountersign are",
        ),
    ] {
        commit_config(
            &repo,
            &format!(
                r#"{{"signing":{{"mode":"unsigned"}},"humanGates":{{"chatApproval":"allowed",{stricter}}}}}"#
            ),
        );
        for cloud in [false, true] {
            let text = run(cloud);
            assert_eq!(
                line_with(&text, "chat-approval:"),
                format!(
                    "chat-approval: off on {base}: humanGates.chatApproval is allowed, but {named} required there, so the core refuses a chat approval"
                ),
                "{stricter} cloud={cloud}"
            );
            assert_eq!(text.matches("\nchat-approval:").count(), 1, "{text}");
        }
    }
    // A config error in the setting is a config error, not off.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"sometimes"}}"#,
    );
    let line = line_with(&run(false), "chat-approval:").to_string();
    assert!(
        line.starts_with(&format!("chat-approval: config error on {base}: ")),
        "{line}"
    );
    assert!(line.contains("chatApproval"), "{line}");
    assert!(line.contains(" Fix: "), "{line}");
    assert!(!line.contains("chat-approval: off"), "{line}");
}

#[cfg(unix)]
fn old_machine_lock_path(temp: &Path) -> std::path::PathBuf {
    let uid = std::process::Command::new("id").arg("-u").output().unwrap();
    assert!(uid.status.success(), "{uid:?}");
    let uid = String::from_utf8(uid.stdout).unwrap();
    temp.join(format!("adlc-next-heavy-step-{}.lock", uid.trim()))
}

#[cfg(unix)]
fn doctor_with_temp(root: &Path, temp: &Path) -> std::process::Command {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(Path::new(BIN).parent().unwrap().to_path_buf())
        .chain(std::env::split_paths(&inherited));
    let mut command = support::command();
    command
        .arg("doctor")
        .current_dir(root)
        .env("HOME", temp.join("home"))
        .env("USERPROFILE", temp.join("home"))
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("TMPDIR", temp)
        .env_remove("ADLC_NEXT_MACHINE_LOCK");
    command
}

#[cfg(unix)]
#[test]
fn doctor_ignores_the_old_machine_lock_files() {
    let root = scratch_repo("doctor-machine-lock");
    let temp = adlc_conformance::fixture::Scratch::temp("doctor-machine-lock");
    let target = temp.join("elsewhere");
    std::os::unix::fs::symlink(&target, old_machine_lock_path(&temp)).unwrap();
    let output = doctor_with_temp(&root, &temp).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(
        !text.lines().any(|line| line.starts_with("machine-lock:")),
        "{text}"
    );
    assert!(!target.exists(), "the link was followed");
}

#[cfg(unix)]
#[test]
fn base_tests_run_while_the_old_lock_file_is_held() {
    use std::time::{Duration, Instant};

    let root = scratch_repo("doctor-held-lock");
    commit_config(&root, r#"{"test":{"command":"git --version"}}"#);
    let temp = adlc_conformance::fixture::Scratch::temp("doctor-held-lock");
    let lock = std::fs::File::create(old_machine_lock_path(&temp)).unwrap();
    lock.lock().unwrap();
    let output = temp.join("doctor-output");
    let mut child = doctor_with_temp(&root, &temp)
        .arg("--run-base-tests")
        .stdout(std::fs::File::create(&output).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let timely = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let status = child.wait().unwrap();
    let text = std::fs::read_to_string(output).unwrap();
    assert!(
        timely,
        "doctor did not finish while the old lock was held:\n{text}"
    );
    assert!(status.success(), "{status}: {text}");
    assert!(
        text.lines().any(|line| line.starts_with("base-tests: ok")),
        "{text}"
    );
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("base-tests: waiting")),
        "{text}"
    );
}

#[test]
fn doctor_says_how_a_cloud_session_loads_the_users_mcp_server() {
    let home = support::tool_dir("doctor-cc-mcp-home");
    let repo = scratch_repo("doctor-cc-mcp-repo");
    let entry = include_str!("../../../../adapters/claude-code/mcp.json");
    std::fs::write(home.path.join(".claude.json"), entry).unwrap();
    let run = |cloud: bool| {
        let mut command = support::command();
        command
            .arg("doctor")
            .current_dir(&repo.path)
            .env("HOME", &home.path)
            .env_remove("USERPROFILE")
            .env("XDG_CONFIG_HOME", home.path.join("config"))
            // Doctor finds the repository with git, so PATH stays as it is.
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_SESSION_ID", "s-1");
        if cloud {
            command.env("CLAUDE_CODE_REMOTE", "true");
        } else {
            command.env_remove("CLAUDE_CODE_REMOTE");
        }
        let output = command.output().unwrap();
        line_with(&String::from_utf8_lossy(&output.stdout), "claude-code-mcp:").to_string()
    };
    let user = home.path.join(".claude.json");
    assert_eq!(
        run(false),
        format!("claude-code-mcp: ok ({})", user.display())
    );
    let line = run(true);
    assert!(
        line.starts_with(&format!(
            "claude-code-mcp: unsure: this is a Claude Code cloud session, and the `adlc-next` server is only in {}, which a cloud session does not always load when it starts.",
            user.display()
        )),
        "{line}"
    );
    assert!(
        line.contains("calls ToolSearch with query `select:mcp__adlc-next__adlc_next`"),
        "{line}"
    );
    assert!(!line.contains("gets no adlc_next tool"), "{line}");
    assert!(line.contains(".mcp.json at the repository root"), "{line}");
    let project = repo.path.join(".mcp.json");
    std::fs::write(&project, entry).unwrap();
    let line = run(true);
    assert!(line.starts_with("claude-code-mcp: ok ("), "{line}");
    assert!(line.ends_with(".mcp.json)"), "{line}");
    assert!(!line.contains(".claude.json"), "{line}");
}

/// A key line of the shape `humanGates.grantKeys` holds, made at run time.
fn synthetic_grant_key() -> String {
    format!("ssh-ed25519 {} synthetic", "A".repeat(68))
}

#[test]
fn doctor_says_it_cannot_read_the_base_when_there_is_no_default_branch_ref() {
    let repo = scratch_repo("doctor-unread-base");
    let home = support::tool_dir("doctor-unread-base-home");
    // A working tree that allows both settings does not change a base that cannot be read.
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"proxyAnswers":"allowed","chatApproval":"allowed"}}"#,
    )
    .unwrap();
    for cloud in [false, true] {
        let mut command = support::command();
        command
            .arg("doctor")
            .current_dir(&repo.path)
            .env("HOME", &home.path)
            .env_remove("USERPROFILE")
            .env_remove("CLAUDE_CODE_REMOTE")
            .env("XDG_CONFIG_HOME", home.path.join("config"));
        if cloud {
            command
                .env("CLAUDECODE", "1")
                .env("CLAUDE_CODE_REMOTE", "true");
        }
        let text = String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned();
        for label in ["proxy-answers", "chat-approval"] {
            let line = line_with(&text, &format!("{label}:"));
            assert_eq!(
                line,
                format!(
                    "{label}: cannot read the base (no default branch ref), so it counts as off"
                ),
                "{text}"
            );
            assert!(!line.contains("allowed"), "{line}");
            assert_eq!(text.matches(&format!("\n{label}:")).count(), 1, "{text}");
        }
    }
}

fn commit_config(repo: &Path, config: &str) {
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
    for args in [
        &["add", "--", ".adlc/config.json"][..],
        &["commit", "-q", "--no-gpg-sign", "-m", "Config"][..],
        // Doctor reads origin's default branch, as a clone has it.
        &["update-ref", "refs/remotes/origin/master", "HEAD"][..],
    ] {
        let status = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

#[test]
fn doctor_says_when_a_cloud_session_has_no_route_to_approve_a_plan() {
    let repo = scratch_repo("doctor-remote-approval");
    let home = support::tool_dir("doctor-remote-approval-home");
    // Chat approval is on by default, so the base turns it off to leave no route.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off"}}"#,
    );
    let run = |cloud: bool| {
        let mut command = support::command();
        command
            .arg("doctor")
            .current_dir(&repo.path)
            .env("HOME", &home.path)
            .env_remove("USERPROFILE")
            .env("XDG_CONFIG_HOME", home.path.join("config"))
            .env("CLAUDECODE", "1");
        if cloud {
            command.env("CLAUDE_CODE_REMOTE", "true");
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    };
    // Outside a cloud session the owner has a terminal, so doctor prints no line.
    let text = run(false);
    assert!(!text.contains("remote-approval:"), "{text}");

    let line = line_with(&run(true), "remote-approval:").to_string();
    assert!(
        line.starts_with(
            "remote-approval: warning: This is a cloud session: the owner has no terminal here"
        ),
        "{line}"
    );
    assert!(
        line.contains("humanGates.grantKeys on refs/remotes/origin/master lists no key"),
        "{line}"
    );
    assert!(line.contains("Fix: Add the owner's SSH public key to humanGates.grantKeys in .adlc/config.json on the default branch"), "{line}");
    assert!(line.contains("stop this run and start a new one"), "{line}");
    assert!(
        line.contains("set humanGates.promptApproval to allowed on the default branch"),
        "{line}"
    );

    commit_config(
        &repo,
        &serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off","grantKeys":[synthetic_grant_key()]}})
            .to_string(),
    );
    assert_eq!(
        line_with(&run(true), "remote-approval:"),
        "remote-approval: ok (1 key in humanGates.grantKeys on refs/remotes/origin/master for adlc-next approve --remote)"
    );
    // A base that allows prompt approvals leaves Claude's own prompt as a route.
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off","promptApproval":"allowed"}}"#,
    );
    let text = run(true);
    assert!(!text.contains("remote-approval:"), "{text}");
    // So does the default: the chat approves.
    commit_config(&repo, r#"{"signing":{"mode":"unsigned"}}"#);
    let text = run(true);
    assert!(!text.contains("remote-approval:"), "{text}");
}

#[test]
fn doctor_says_when_a_base_requires_remote_approvals_but_lists_no_key() {
    let repo = scratch_repo("doctor-remote-required");
    let home = support::tool_dir("doctor-remote-required-home");
    commit_config(
        &repo,
        r#"{"signing":{"mode":"unsigned"},"humanGates":{"remoteApproval":"required"}}"#,
    );
    // No Claude Code variables: the base alone closes every other route.
    let output = support::command()
        .arg("doctor")
        .current_dir(&repo.path)
        .env("HOME", &home.path)
        .env_remove("USERPROFILE")
        .env("XDG_CONFIG_HOME", home.path.join("config"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let line = line_with(&text, "remote-approval:");
    assert!(
        line.starts_with(
            "remote-approval: warning: The run base sets humanGates.remoteApproval to required"
        ),
        "{line}"
    );
    assert!(
        line.contains("lists no key, so no run can pass plan approval"),
        "{line}"
    );
}

/// The `remote-key` line resolves git's `user.signingkey` as git does: `~` is the `HOME` of the process.
/// Unix only: git for Windows prints the expanded path with forward slashes.
#[cfg(unix)]
#[test]
fn doctor_remote_key_reads_the_git_signing_key_under_home() {
    let root = scratch_repo("doctor-remote-key-home");
    let home = root.join("owner-home");
    std::fs::create_dir_all(home.join("keys")).unwrap();
    for (key, value) in [("gpg.format", "ssh"), ("user.signingkey", "~/keys/owner")] {
        let status = adlc_conformance::test_env::git()
            .args(["config", "--local", key, value])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success(), "git config {key}");
    }
    let mut paths = vec![binary_dir().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(paths).unwrap();
    let run = || {
        let output = support::command()
            .arg("doctor")
            .current_dir(&root)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env_remove("USERPROFILE")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GH_CONFIG_DIR")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env("PATH", &path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    // No public half under HOME: the line names the expanded path, not a fixed one.
    let text = run();
    let line = text
        .lines()
        .find(|line| line.starts_with("remote-key:"))
        .unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        line,
        format!(
            "remote-key: warning: cannot read the public half of {}; pass --key to approve, stop, archive, reopen or answer with --remote.",
            home.join("keys/owner").display()
        )
    );
    // With the public half under HOME, doctor reads it. This repository has no default
    // branch to check against, so it prints no line rather than a warning.
    let public = format!("ssh-ed25519 {} owner", "A".repeat(68));
    std::fs::write(home.join("keys/owner.pub"), public).unwrap();
    let text = run();
    assert!(!text.contains("remote-key:"), "{text}");
    // With a default branch, an unlisted key is a warning only when the base needs a listed
    // owner key. Otherwise only `--remote` reads the list, and the line is a note.
    let listed = serde_json::json!([synthetic_grant_key()]);
    for (config, start) in [
        (
            serde_json::json!({"signing":{"mode":"unsigned"}}),
            "remote-key: note:",
        ),
        (
            serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"strict"}}),
            "remote-key: note:",
        ),
        (
            serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"remoteApproval":"required"}}),
            "remote-key: warning:",
        ),
        (
            serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"ownerCountersign":"required"}}),
            "remote-key: warning:",
        ),
        (
            serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off"}}),
            "remote-key: warning:",
        ),
        (
            serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"chatApproval":"off","promptApproval":"allowed"}}),
            "remote-key: note:",
        ),
        (
            serde_json::json!({"signing":{"mode":"unsigned"},"humanGates":{"remoteApproval":"required","grantKeys":listed}}),
            "remote-key: ok",
        ),
    ] {
        commit_config(&root, &config.to_string());
        let text = run();
        let line = text
            .lines()
            .find(|line| line.starts_with("remote-key:"))
            .unwrap_or_else(|| panic!("{config}: {text}"));
        assert!(line.starts_with(start), "{config}: {line}");
        if start == "remote-key: note:" {
            assert!(line.contains("--remote"), "{config}: {line}");
        }
    }
}

/// A config key that this core does not know, in a checkout that proves the core older, says that the
/// core is older than the repository and names the update routes, not "remove the key".
#[test]
fn doctor_says_the_core_is_older_than_the_repository_for_a_newer_key() {
    let root = scratch_repo("doctor-core-older");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::create_dir_all(root.join("crates/adlc-core")).unwrap();
    std::fs::write(
        root.join("crates/adlc-core/Cargo.toml"),
        "[package]\nname = \"adlc-core\"\nversion.workspace = true\n",
    )
    .unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"999.0.0\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"humanGates":{"futureKey":"allowed"}}"#,
    )
    .unwrap();
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    let gates = text
        .lines()
        .find(|line| line.starts_with("human-gates: missing: "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        gates.contains("This core is older than the repository: adlc-next ")
            && gates.contains("is below version 999.0.0 of this checkout")
            && gates.contains("unknown key humanGates.futureKey")
            && gates.contains("Fix: Do not remove the key. Update the core.")
            && gates.contains("Run adlc-next update in the shell")
            && gates.contains("--yes")
            && !gates.contains("Remove it"),
        "{gates}"
    );
    let core = text
        .lines()
        .find(|line| line.starts_with("core: older than the repository: adlc-next "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(core.contains("Fix: Update the core."), "{core}");
    assert!(core.contains("--yes"), "{core}");
    assert!(
        text.find("\ncore: older").unwrap() < text.find("\nsigning: note:").unwrap(),
        "{text}"
    );

    // In a checkout that does not prove an order, the key may be newer or a typo: the original
    // message stays, with one more sentence.
    std::fs::remove_file(root.join("Cargo.toml")).unwrap();
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("human-gates: missing: .adlc/config.json or the policy file: unknown key humanGates.futureKey. Remove it;")
            && text.contains("This core may be older than the repository: adlc-next ")
            && text.contains("does not know humanGates.futureKey, and a newer adlc-next may. If so, do not remove the key. Fix: ")
            && text.contains("Run adlc-next update in the shell")
            && !text.contains("\ncore: older"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_warns_about_a_token_that_github_says_cannot_push() {
    let (root, _origin) = bound_repo("doctor-github-no-push");
    let tools = tools("doctor-github-no-push-tools", &["git", "curl"]);
    let path = std::env::join_paths([binary_dir(), tools.path.as_path()]).unwrap();
    let token = ["synthetic", "no-push", &std::process::id().to_string()].join("-");
    let (url, _seen) = github_api_answering(
        Some(200),
        r#"{"full_name":"acme/widget","permissions":{"pull":true,"push":false}}"#,
    );
    let output = repo_doctor(
        &root,
        &path,
        &[
            ("GH_TOKEN", token.as_ref()),
            ("GITHUB_API_URL", url.as_ref()),
            ("GITHUB_REPOSITORY", "acme/widget".as_ref()),
        ],
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    let line = line_with(&text, "gh-auth:");
    assert!(
        line.starts_with(
            "gh-auth: warning: the token reads acme/widget, but GitHub says it cannot push to it"
        ) && line.contains("Fix: use a token with write access to acme/widget"),
        "{text}"
    );
    assert!(!text.contains(&token), "{text}");
}

#[test]
fn doctor_names_a_missing_key_file_and_a_signing_program_in_clone_config() {
    use evidence_support::git;
    let root = scratch_repo("doctor-signing-problems");
    let key = root.join("no-such-key");
    git(&root, &["config", "gpg.format", "ssh"]);
    git(&root, &["config", "user.signingkey", key.to_str().unwrap()]);
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        !text.lines().any(|line| line == "git-signing: ok"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "\ngit-signing: missing: user.signingkey names the file {}, which does not exist, so git cannot sign. Fix: ",
            key.display()
        )),
        "{text}"
    );

    // A signing program path in the clone's own config is refused by the signer, so doctor says so.
    std::fs::write(&key, "").unwrap();
    git(&root, &["config", "gpg.ssh.program", "/fixture/bin/signer"]);
    let output = model_doctor(&root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        !text.lines().any(|line| line == "git-signing: ok"),
        "{text}"
    );
    let line = line_with(&text, "git-signing: missing:");
    assert!(
        line.contains("gpg.ssh.program") && line.contains("Fix: Move gpg.ssh.program"),
        "{text}"
    );
}
