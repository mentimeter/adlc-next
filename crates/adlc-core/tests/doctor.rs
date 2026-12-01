#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod evidence_support;
mod support;
use std::path::Path;
use std::process::Output;
use support::{BIN, scratch_repo};

fn doctor(root: &Path, xdg: bool, path: &Path) -> Output {
    let mut c = support::command();
    c.arg("doctor")
        .env("HOME", root)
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
fn binary_dir() -> &'static Path {
    Path::new(BIN).parent().unwrap()
}

fn model_doctor(root: &Path, stub: &adlc_models::stub::Stub, key: bool) -> Output {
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
        .env_remove("AI_GATEWAY_API_KEY")
        .env("ADLC_AI_GATEWAY_URL", stub.url())
        .env("PATH", std::env::join_paths(paths).unwrap());
    if key {
        command.env(
            "AI_GATEWAY_API_KEY",
            ["synthetic", "doctor", "key"].join("-"),
        );
    }
    command.output().unwrap()
}

#[test]
fn doctor_discovers_unpinned_roles_with_a_pinned_judge() {
    let root = scratch_repo("doctor-pinned-judge-unpinned-roles");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"mid":["acme/mid","globex/mid"],"frontier":["acme/first","globex/next"]},"roles":{"reviewer":{"model":"acme/default","effort":"high"},"reviewer.tests":"acme/tests","judge":"acme/judge"}}}"#).unwrap();
    let stub = adlc_models::stub::Stub::with_catalogue(
        vec![],
        adlc_models::stub::Response::json(
            200,
            serde_json::json!({"data":[{"id":"globex/mid"},{"id":"globex/next"}]}),
        ),
    );
    let output = model_doctor(&root, &stub, true);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("model judge: acme/judge (pinned, effort: default); pinned"),
        "{text}"
    );
    let line = text
        .lines()
        .find(|line| line.starts_with("model second-opinion:"))
        .unwrap();
    assert!(
        line.contains("fallback globex/next (acme/first not listed)"),
        "{line}"
    );
    for name in ["planner", "builder", "verifier", "fixer"] {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("model {name}:")))
            .unwrap();
        assert!(!line.contains(", fallback "), "{line}");
    }
    assert_eq!(stub.catalogue_requests().len(), 1);
    assert!(stub.requests().is_empty());
}

#[test]
fn doctor_reports_judge_endpoint_and_missing_key() {
    let root = scratch_repo("doctor-judge-endpoint");
    let stub = adlc_models::stub::Stub::start(vec![]);
    let key = ["synthetic", "endpoint", &std::process::id().to_string()].join("-");
    for with_key in [true, false] {
        let mut command = support::command();
        command
            .arg("doctor")
            .current_dir(&root)
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("home/config"))
            .env_remove("GH_CONFIG_DIR")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_ENTERPRISE_TOKEN")
            .env_remove("GITHUB_ENTERPRISE_TOKEN")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("AI_GATEWAY_API_KEY")
            .env("PATH", binary_dir())
            .env("ADLC_JUDGE_URL", stub.url())
            .env("ADLC_JUDGE_MODEL", "acme/endpoint");
        if with_key {
            command.env("ADLC_JUDGE_API_KEY", &key);
        } else {
            command.env_remove("ADLC_JUDGE_API_KEY");
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(!text.contains(&key), "{text}");
        if with_key {
            let line = text
                .lines()
                .find(|line| line.starts_with("model judge:"))
                .unwrap();
            assert!(
                line.contains("acme/endpoint")
                    && line.contains("ADLC_JUDGE_URL")
                    && line.contains("127.0.0.1")
                    && line.contains("fallback"),
                "{line}"
            );
        } else {
            assert!(
                text.lines()
                    .any(|line| line.contains("missing:") && line.contains("ADLC_JUDGE_API_KEY")),
                "{text}"
            );
        }
    }
}

#[test]
fn doctor_names_missing_endpoint_url_for_key_only() {
    let root = scratch_repo("doctor-judge-key-only");
    let key = ["synthetic", "endpoint", &std::process::id().to_string()].join("-");
    let output = support::command()
        .arg("doctor")
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env_remove("GH_CONFIG_DIR")
        .env_remove("AI_GATEWAY_API_KEY")
        .env_remove("ADLC_JUDGE_URL")
        .env("ADLC_JUDGE_API_KEY", &key)
        .env("PATH", binary_dir())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.lines().any(
            |line| line.contains("judge-endpoint: missing:") && line.contains("ADLC_JUDGE_URL")
        ),
        "{text}"
    );
    assert!(!text.contains(&key));
}

#[test]
fn doctor_reports_unlisted_role_fallback() {
    let root = scratch_repo("doctor-role-fallback");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"models":{"strengths":{"frontier":["acme/first","globex/next"]}}}"#,
    )
    .unwrap();
    let stub = adlc_models::stub::Stub::with_catalogue(
        vec![],
        adlc_models::stub::Response::json(200, serde_json::json!({"data":[{"id":"globex/next"}]})),
    );
    let output = model_doctor(&root, &stub, true);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .find(|line| line.starts_with("model second-opinion:"))
        .unwrap();
    assert!(
        line.contains("fallback globex/next (acme/first not listed)"),
        "{line}"
    );
}

#[test]
fn doctor_reports_ignored_run_documents() {
    let root = scratch_repo("doctor-ignored-documents");
    std::fs::write(root.join(".gitignore"), ".adlc/*\n").unwrap();
    let stub = adlc_models::stub::Stub::start(vec![]);
    let output = model_doctor(&root, &stub, false);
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
    let stub = adlc_models::stub::Stub::start(vec![]);
    let output = model_doctor(&root, &stub, false);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    let row = text.find("run-documents: ok\n").unwrap();
    assert!(row < text.find("model planner:").unwrap(), "{text}");
    assert!(row < text.find("\nsigning: note:").unwrap(), "{text}");
}

#[test]
fn doctor_run_document_advice_does_not_refer_to_start_or_committing_excludes() {
    for nested in [false, true] {
        let root = scratch_repo("doctor-ignore-advice");
        if nested {
            std::fs::create_dir_all(root.join(".adlc")).unwrap();
            std::fs::write(root.join(".adlc/.gitignore"), "*\n").unwrap();
        } else {
            std::fs::write(root.join(".git/info/exclude"), ".adlc/*\n").unwrap();
        }
        let stub = adlc_models::stub::Stub::start(vec![]);
        let output = model_doctor(&root, &stub, false);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        let row = text
            .lines()
            .find(|line| line.starts_with("run-documents: missing:"))
            .unwrap();
        assert!(!row.contains("start") && !row.contains("commit"), "{row}");
        assert!(row.contains("Fix:"), "{row}");
    }
}

#[test]
fn doctor_lists_all_roles_and_unknown_jev_without_a_key() {
    use adlc_models::stub::Stub;
    let root = scratch_repo("doctor-model-roles");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"cheap":"acme/small","mid":["acme/mid","globex/mid"],"frontier":"globex/large"},"effort":{"mid":"medium"},"roles":{"planner":{"model":"globex/planner","effort":"high"},"reviewer.tests":"cheap","reviewer.security":"frontier"}}}"#).unwrap();
    let stub = Stub::start(vec![]);
    let output = model_doctor(&root, &stub, false);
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
    assert_eq!(lines.len(), 9, "{text}");
    for role in [
        "planner",
        "builder",
        "verifier",
        "fixer",
        "second-opinion",
        "judge",
        "reviewer",
        "reviewer.tests",
        "reviewer.security",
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
    let judge = lines
        .iter()
        .find(|line| line.starts_with("model judge:"))
        .unwrap();
    for expected in [
        "acme/small",
        "cheap",
        "effort: default",
        "unknown",
        "fallback",
        "answers",
    ] {
        assert!(judge.contains(expected), "{judge}");
    }
    assert!(stub.requests().is_empty());
    assert!(stub.catalogue_requests().is_empty());
}

#[test]
fn doctor_names_jev_when_listed_without_calling_a_model() {
    use adlc_models::{
        JEV,
        stub::{Response, Stub},
    };
    let root = scratch_repo("doctor-jev");
    let stub = Stub::with_catalogue(
        vec![],
        Response::json(200, serde_json::json!({"data":[{"id":JEV}]})),
    );
    let output = model_doctor(&root, &stub, true);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .find(|line| line.starts_with("model judge:"))
        .unwrap();
    assert!(line.contains(JEV), "{line}");
    assert!(line.ends_with("; jev"), "{line}");
    assert!(line.contains("cheap, effort: default"), "{line}");
    assert_eq!(stub.catalogue_requests().len(), 1);
    assert!(stub.requests().is_empty());
}

#[test]
fn doctor_keeps_pins_and_shows_same_family_advice() {
    use adlc_models::stub::Stub;
    let root = scratch_repo("doctor-pinned-models");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"mid":["acme/mid","globex/mid"]},"roles":{"reviewer":{"model":"acme/default","effort":"high"},"reviewer.tests":"acme/tests","judge":"acme/judge"}}}"#).unwrap();
    let stub = Stub::start(vec![]);
    let output = model_doctor(&root, &stub, true);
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
        text.contains("model judge: acme/judge (pinned, effort: default); pinned"),
        "{text}"
    );
    assert!(stub.catalogue_requests().is_empty());
    assert!(stub.requests().is_empty());
}

#[test]
fn doctor_marks_virtual_families_and_unused_prefixes() {
    use adlc_models::stub::Stub;
    let root = scratch_repo("doctor-virtual-families");
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(root.join(".adlc/config.json"), r#"{"models":{"strengths":{"cheap":"acme/small","mid":"virt/mid","frontier":"virt/frontier"},"virtualFamilies":["virt","spare"]}}"#).unwrap();
    let stub = Stub::start(vec![]);
    let output = model_doctor(&root, &stub, false);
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
        text.contains("models: note: models.virtualFamilies lists spare, but no strength or pinned role uses a spare/ model."),
        "{text}"
    );
    assert!(!text.contains("lists virt,"), "{text}");
}

#[test]
fn doctor_names_fallback_when_catalogue_is_unavailable() {
    let root = scratch_repo("doctor-catalogue-failure");
    let stub = adlc_models::stub::Stub::start(vec![]);
    let output = model_doctor(&root, &stub, true);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .find(|line| line.starts_with("model judge:"))
        .unwrap();
    let fallback = adlc_models::resolve(
        &adlc_models::ModelsConfig::builtin(),
        &adlc_models::Role::Judge,
    );
    assert!(line.contains(fallback.model.as_str()), "{line}");
    assert!(line.contains("fallback"), "{line}");
    assert!(line.contains("catalogue unavailable"), "{line}");
    assert_eq!(stub.catalogue_requests().len(), 1);
    assert!(stub.requests().is_empty());
}

#[cfg(unix)]
#[test]
fn doctor_reports_stalled_gh_auth_as_missing_without_failing() {
    use std::time::{Duration, Instant};

    let root = scratch_repo("doctor-stalled-gh");
    let gh = root.join("gh");
    // Use exec and an absolute path so killing gh leaves no sleeping child.
    // Doctor runs gh from plain PATH, so a gh inside the checkout still runs.
    support::write_executable_in_checkout(&gh, "#!/bin/sh\nexec /bin/sleep 60\n", 0o700);
    let path = std::env::join_paths([root.as_path(), binary_dir()]).unwrap();
    let start = Instant::now();
    let output = doctor(&root, true, Path::new(&path));
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_secs(5), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(30), "{elapsed:?}");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("gh-auth: missing:"), "{text}");
    assert!(text.contains("did not answer within 5 seconds"), "{text}");
    assert!(text.contains("Fix: gh auth login"), "{text}");
    assert!(
        text.contains("$XDG_CONFIG_HOME/gh") && text.contains("GH_CONFIG_DIR"),
        "{text}"
    );

    let start = Instant::now();
    let output = doctor(&root, false, Path::new(&path));
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_secs(5), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(30), "{elapsed:?}");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("gh-auth: missing:"), "{text}");
    assert!(text.contains("did not answer within 5 seconds"), "{text}");
    assert!(text.contains("Fix: gh auth login"), "{text}");
}

#[test]
fn doctor_names_the_signing_key_limit() {
    let root = scratch_repo("doctor-signing-limit");
    let output = doctor(&root, true, binary_dir());
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let note = text.lines().find(|line| line.starts_with("signing: note:"));
    assert!(note.is_some(), "{text}");
    let note = note.unwrap();
    for word in ["approve", "touch", "passphrase"] {
        assert!(note.contains(word), "{note}");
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
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("PATH", binary_dir())
        .env("ADLC_CURL", curl)
        .env_remove("OPENCODE_CONFIG_DIR")
        .env(
            "AI_GATEWAY_API_KEY",
            ["synthetic", "doctor", "key"].join("-"),
        )
        .env(
            "ADLC_JUDGE_API_KEY",
            ["synthetic", "judge", "key"].join("-"),
        )
        .env_remove("GH_CONFIG_DIR")
        .env_remove("ADLC_NEXT_BIN")
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn doctor_warns_about_missing_curl_without_failing() {
    let output = doctor_with_curl("doctor-missing-curl", None);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("warning") && text.contains("curl") && text.contains("ADLC_CURL"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_warns_about_old_curl_without_failing() {
    let output = doctor_with_curl("doctor-old-curl", Some("echo 'curl 7.53.1 test'"));
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("warning") && text.contains("7.53.1") && text.contains("7.54.0"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn doctor_checks_minimum_curl_without_forwarding_the_gateway_key() {
    let output = doctor_with_curl(
        "doctor-curl-no-key",
        Some(
            "test -z \"${AI_GATEWAY_API_KEY}\" || exit 1\ntest -z \"${ADLC_JUDGE_API_KEY}\" || exit 1\necho 'curl 7.54.0 test'",
        ),
    );
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("curl: 7.54.0"), "{text}");
    assert!(!text.contains("warning"), "{text}");
}

#[cfg(unix)]
#[test]
fn doctor_reports_curl_version() {
    let output = doctor_with_curl("doctor-curl-version", Some("echo 'curl 8.7.1 test'"));
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("curl: 8.7.1"), "{text}");
}
#[test]
fn doctor_installs_then_reports_ok() {
    let root = scratch_repo("doctor-install");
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
}

#[test]
fn doctor_installs_and_updates_the_report_skill() {
    let root = scratch_repo("doctor-report-skill");
    let skill = root.join("config/opencode/skills/adlc-next-report-issue/SKILL.md");
    let run = |expected: &str, ok: bool| {
        let output = doctor(&root, true, binary_dir());
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        assert!(lines.any(|line| line.starts_with("plugin:")), "{text}");
        let expected_line = format!("skill: {expected} ({})", skill.display());
        assert!(lines.any(|line| line == expected_line), "{text}");
        assert!(
            lines.any(|line| line.starts_with("signing: note:")),
            "{text}"
        );
        assert_eq!(text.lines().last() == Some("OK"), ok, "{text}");
    };
    run("installed", false);
    let source = std::fs::read_to_string(report_skill_source()).unwrap();
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), source);
    run("up to date", true);
    std::fs::write(&skill, "stale").unwrap();
    run("updated", false);
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), source);
}

#[test]
fn doctor_does_not_install_the_report_skill_if_plugin_install_fails() {
    let root = scratch_repo("doctor-report-skill-blocked");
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
    let template = include_str!("../../../.github/ISSUE_TEMPLATE/tester-report.md");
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
    let reads = root.join("override");
    let installs = root.join("config").join("opencode");
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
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
    let output = support::command()
        .arg("doctor")
        .env("HOME", &root)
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
fn doctor_reports_binary_not_on_path() {
    let root = scratch_repo("doctor-no-path");
    let r = doctor(&root, true, &root);
    assert!(!r.status.success());
    let text = String::from_utf8_lossy(&r.stdout);
    assert!(
        text.contains("PATH") && text.contains("adlc-next"),
        "{text}"
    );
}
#[test]
fn doctor_falls_back_to_home_config() {
    let root = scratch_repo("doctor-home");
    let r = doctor(&root, false, binary_dir());
    assert!(r.status.success());
    assert!(
        root.join(".config/opencode/plugins/adlc-next/index.ts")
            .is_file()
    );
}

#[cfg(windows)]
#[test]
fn doctor_falls_back_to_userprofile_when_home_is_unset() {
    let root = scratch_repo("doctor-userprofile");
    let r = support::command()
        .arg("doctor")
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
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
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let link = bin.join("adlc-next");
    std::os::unix::fs::symlink(BIN, &link).unwrap();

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
    std::fs::create_dir(root.join("bin")).unwrap();
    std::os::unix::fs::symlink(BIN, root.join("bin/adlc-next")).unwrap();
    let output = support::command()
        .arg("doctor")
        .current_dir(&root)
        .env("HOME", &root)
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

#[test]
fn doctor_pins_the_canonical_binary_before_reporting_a_different_binary_on_path() {
    let root = scratch_repo("doctor-different-binary");
    let other = root.join(Path::new(BIN).file_name().unwrap());
    support::write_executable(&other, "#!/bin/sh\nexit 0\n", 0o700);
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

#[test]
fn doctor_pins_the_canonical_binary_before_reporting_it_missing_on_path() {
    let root = scratch_repo("doctor-binary-pin-no-path");
    let output = doctor(&root, true, &root);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{text}");
    assert_binary_pin(
        &root.join("config/opencode/plugins/adlc-next/binary.json"),
        &Path::new(BIN).canonicalize().unwrap(),
        &text,
    );
    assert!(text.contains("adlc-next is not on PATH"), "{text}");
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
    let stub = adlc_models::stub::Stub::start(vec![]);
    let output = model_doctor(&root, &stub, false);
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
        row.contains("Fix: Make origin accept pushes to refs/adlc/*"),
        "{row}"
    );
    assert!(
        text.find(row).unwrap() < text.find("\nsigning: note:").unwrap(),
        "{text}"
    );

    git(&remote, &["config", "--unset", "receive.hideRefs"]);
    let output = model_doctor(&root, &stub, false);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\npublication: ok\n"), "{text}");
    assert_eq!(
        git(&remote, &["for-each-ref", "refs/adlc/"]),
        "",
        "the probe leaves no ref on origin"
    );
}

#[test]
fn doctor_without_origin_reports_local_publication() {
    let root = scratch_repo("doctor-publication-local");
    let stub = adlc_models::stub::Stub::start(vec![]);
    let output = model_doctor(&root, &stub, false);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("\npublication: ok (no origin; runs stay local)\n"),
        "{text}"
    );
}
