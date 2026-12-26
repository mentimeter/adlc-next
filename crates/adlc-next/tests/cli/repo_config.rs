use crate::support;

use adlc_evidence::Signer;
use adlc_models::{ModelsConfig, Role, resolve, resolve_reviewer};
use adlc_packs::config::{select_test_command, static_checks, test_command};
use std::{collections::BTreeSet, path::Path};

#[test]
fn repository_config_is_accepted_by_every_reader() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".adlc/config.json"))
        .expect("restore the repository's .adlc/config.json");
    let full_command = "cargo nextest run --workspace --offline";
    assert_eq!(
        test_command(&root, adlc_packs::config::At::Worktree)
            .unwrap()
            .as_deref(),
        Some(full_command)
    );

    // CI runs the broad tests, and the named check is the one workflow job that needs
    // every Rust test job.
    assert_eq!(
        adlc_packs::config::ci_checks(&root, adlc_packs::config::At::Worktree).unwrap(),
        Some(vec!["rust (ubuntu-latest)".to_string()])
    );
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let scopes = value["test"]["scopes"].as_array().unwrap();
    let crates: Vec<_> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().unwrap().is_dir())
        .collect();
    let scripts_paths = serde_json::json!([
        ".github/scripts/**",
        ".github/workflows/pr-intake.yml",
        ".github/ISSUE_TEMPLATE/**",
        "CONTRIBUTING.md",
        "install.sh"
    ]);
    let scripts: Vec<_> = scopes
        .iter()
        .filter(|scope| scope["paths"] == scripts_paths)
        .collect();
    assert_eq!(
        scripts.len(),
        1,
        "expected exactly one scope for .github/scripts"
    );
    assert_eq!(scripts[0]["command"], "node .github/scripts/run-tests.ts");
    // The core's command runner refuses these characters (crates/adlc-packs/src/command.rs).
    // Until the config reader refuses them too (#285), keep them out of every test command.
    let commands = std::iter::once(&value["test"]["command"])
        .chain(scopes.iter().map(|scope| &scope["command"]));
    for command in commands {
        let command = command.as_str().unwrap();
        assert!(
            !command.chars().any(|c| "|&;<>()$`'\"\\*?~\n\r".contains(c)),
            "{command} has a character the command runner refuses"
        );
    }
    // Doctor's mutation-scope check finds no tracked test data file without a scope.
    if let adlc_packs::mutation::ScopeCover::Uncovered { data_files, .. } =
        adlc_packs::mutation::scope_cover(&root).unwrap()
    {
        assert!(
            data_files.is_empty(),
            "tracked test data files without a test.scopes entry: {data_files:?}"
        );
    }
    // Core, conformance, the binary tests and the schema share one scope; every other crate
    // scope belongs to exactly one crate. The scripts scope, the OpenCode adapter scope and each
    // vector folder scope belong to no crate.
    assert_eq!(scopes.len(), crates.len() - 1 + VECTOR_FOLDERS.len());
    for folder in VECTOR_FOLDERS {
        let paths = serde_json::json!([format!("conformance/vectors/{folder}/**")]);
        let matching: Vec<_> = scopes
            .iter()
            .filter(|scope| scope["paths"] == paths)
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "expected exactly one scope for conformance/vectors/{folder}"
        );
        assert!(
            matching[0]["command"]
                .as_str()
                .is_some_and(|command| command.starts_with("cargo nextest run --offline -p ")),
            "expected a cargo nextest command for conformance/vectors/{folder}"
        );
    }
    let opencode: Vec<_> = scopes
        .iter()
        .filter(|scope| scope["paths"] == serde_json::json!(OPENCODE_PATHS))
        .collect();
    assert_eq!(
        opencode.len(),
        1,
        "expected exactly one scope for adapters/opencode"
    );
    assert_eq!(opencode[0]["command"], OPENCODE_COMMAND);
    let core_and_conformance = serde_json::json!(CORE_AND_CONFORMANCE_PATHS);
    let shared: Vec<_> = scopes
        .iter()
        .filter(|scope| scope["paths"] == core_and_conformance)
        .collect();
    assert_eq!(
        shared.len(),
        1,
        "expected exactly one scope for adlc-core, adlc-conformance, adlc-next and adlc-schema"
    );
    assert_eq!(shared[0]["command"], CORE_AND_CONFORMANCE_COMMAND);
    let changed = ["crates/adlc-next/tests/it/worktree.rs".to_string()];
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &changed)
        .unwrap()
        .unwrap();
    let narrowed = adlc_packs::test_targets::for_changed_tests(&root, &selected, &changed);
    // A literal module filter here would make the selector treat that module as shared.
    let module = Path::new(&changed[0])
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        narrowed.command,
        format!(
            "cargo nextest run --offline -p adlc-conformance -p adlc-core -p adlc-next -p adlc-schema -E 'package(=adlc-next) & kind(=test) & binary(=it) & (test(/^{module}::/))'"
        )
    );
    for (crate_dir, test_module) in [
        ("adlc-conformance", "affected_tests_contract"),
        ("adlc-evidence", "batch_parity"),
        ("adlc-gate", "bot_accounts"),
        ("adlc-models", "model_base_parse"),
        ("adlc-mutator", "language_free"),
        ("adlc-packs", "autocrlf_config"),
        ("adlc-review", "binary_files"),
        ("adlc-signals", "no_judge_scope"),
        ("adlc-ticket", "missing_plan_files"),
    ] {
        let changed = [format!("crates/{crate_dir}/tests/it/{test_module}.rs")];
        let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &changed)
            .unwrap()
            .unwrap();
        let narrowed = adlc_packs::test_targets::for_changed_tests(&root, &selected, &changed);
        let base = if crate_dir == "adlc-conformance" {
            CORE_AND_CONFORMANCE_COMMAND.to_owned()
        } else {
            format!("cargo nextest run --offline -p {crate_dir}")
        };
        assert_eq!(
            narrowed.command,
            format!(
                "{base} -E 'package(={crate_dir}) & kind(=test) & binary(=it) & (test(/^{test_module}::/))'"
            ),
            "{crate_dir}"
        );
    }
    // A change to an inline test module in the library and a shared test file that an
    // integration test includes by path narrows to both targets without a whole suite.
    let changed = [
        "crates/adlc-core/src/session_title.rs".to_string(),
        "crates/adlc-next/tests/support/builder_session.rs".to_string(),
    ];
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &changed)
        .unwrap()
        .unwrap();
    let narrowed = adlc_packs::test_targets::for_changed_tests(&root, &selected, &changed);
    assert_eq!(
        narrowed.command,
        "cargo nextest run --offline -p adlc-conformance -p adlc-core -p adlc-next -p adlc-schema -E 'package(=adlc-core) & (kind(=lib) | kind(=proc-macro)) & (test(/^session_title::/)) | package(=adlc-next) & kind(=test) & binary(=it) & (test(/^full_lifecycle::/))'"
    );
    // A shared test file that the library includes under `#[cfg(test)]` runs in the library
    // test target, with the filter of the module that includes it.
    let changed = ["crates/adlc-packs/tests/support/hostile_config_unit.rs".to_string()];
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &changed)
        .unwrap()
        .unwrap();
    let narrowed = adlc_packs::test_targets::for_changed_tests(&root, &selected, &changed);
    assert_eq!(
        narrowed.command,
        "cargo nextest run --offline -p adlc-packs -E 'package(=adlc-packs) & (kind(=lib) | kind(=proc-macro)) & (test(/^hostile_config_unit::/))'"
    );
    let checks = adlc_packs::config::repository_checks_from(&text).unwrap();
    let root_clippy: Vec<_> = checks
        .iter()
        .filter(|check| check.name == "clippy")
        .collect();
    assert_eq!(
        root_clippy.len(),
        1,
        "expected exactly one root clippy check"
    );
    assert_eq!(
        root_clippy[0].paths,
        Some(vec!["Cargo.toml".into(), "Cargo.lock".into()])
    );
    let lock = ["Cargo.lock".to_string()];
    let lock_clippy: Vec<_> = checks
        .iter()
        .filter(|check| check.name.starts_with("clippy") && !check.matching(&lock).is_empty())
        .map(|check| check.name.as_str())
        .collect();
    assert_eq!(lock_clippy, ["clippy"]);
    for entry in crates {
        let manifest = std::fs::read_to_string(entry.path().join("Cargo.toml")).unwrap();
        let mut in_package = false;
        let package = manifest
            .lines()
            .find_map(|line| {
                let line = line.trim();
                if line.starts_with('[') {
                    in_package = line == "[package]";
                }
                if in_package {
                    let (key, value) = line.split_once('=')?;
                    if key.trim() == "name" {
                        return Some(value.trim().trim_matches('"'));
                    }
                }
                None
            })
            .expect("set name in the crate's [package] table");
        let crate_dir = entry.file_name();
        let crate_dir = crate_dir.to_str().unwrap();
        let short = package.strip_prefix("adlc-").unwrap_or(package);
        let expected_check = format!("clippy-{short}");
        let per_crate: Vec<_> = checks
            .iter()
            .filter(|check| check.name == expected_check)
            .collect();
        assert_eq!(per_crate.len(), 1, "expected one {expected_check} check");
        assert_eq!(
            per_crate[0].command,
            format!("cargo clippy --offline --all-targets -p {package} -- -D warnings")
        );
        assert_eq!(
            per_crate[0].paths,
            Some(vec![format!("crates/{crate_dir}/**")])
        );
        let lint_only = [format!("crates/{crate_dir}/src/lib.rs")];
        let matching: Vec<_> = checks
            .iter()
            .filter(|check| {
                check.name.starts_with("clippy") && !check.matching(&lint_only).is_empty()
            })
            .map(|check| check.name.as_str())
            .collect();
        assert_eq!(
            matching,
            [expected_check.as_str()],
            "a lint-only change in {package} runs only its clippy check"
        );
        if matches!(
            package,
            "adlc-core" | "adlc-conformance" | "adlc-next" | "adlc-schema"
        ) {
            continue;
        }
        let paths = serde_json::json!([
            format!("crates/{}/**", entry.file_name().to_str().unwrap()),
            "docs/decisions/**"
        ]);
        let matching: Vec<_> = scopes
            .iter()
            .filter(|scope| scope["paths"] == paths)
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "expected exactly one scope for {package}"
        );
        assert_eq!(
            matching[0]["command"],
            format!("cargo nextest run --offline -p {package}")
        );
    }

    let scoped = select_test_command(
        &root,
        adlc_packs::config::At::Worktree,
        &[
            "crates/adlc-gate/src/git.rs".into(),
            "crates/adlc-gate/tests/gate.rs".into(),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(scoped.command, "cargo nextest run --offline -p adlc-gate");
    assert_eq!(
        scoped.paths.unwrap(),
        ["crates/adlc-gate/**", "docs/decisions/**"]
    );
    let scripts = select_test_command(
        &root,
        adlc_packs::config::At::Worktree,
        &[
            ".github/scripts/pr-intake.ts".into(),
            ".github/scripts/pr-intake.test.ts".into(),
            ".github/workflows/pr-intake.yml".into(),
            ".github/ISSUE_TEMPLATE/bug_report.yml".into(),
            "CONTRIBUTING.md".into(),
            "install.sh".into(),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(scripts.command, "node .github/scripts/run-tests.ts");
    let installer = select_test_command(
        &root,
        adlc_packs::config::At::Worktree,
        &["install.sh".into()],
    )
    .unwrap()
    .unwrap();
    assert_eq!(installer.command, "node .github/scripts/run-tests.ts");
    for files in [
        vec![".github/workflows/ci.yml".into()],
        vec!["Cargo.toml".into()],
        vec![".adlc/config.json".into()],
        vec![
            "crates/adlc-next/src/main.rs".into(),
            "docs/contract.md".into(),
            ".adlc/config.json".into(),
        ],
    ] {
        let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
            .unwrap()
            .unwrap();
        assert_eq!(selected.command, full_command);
        assert!(selected.paths.is_none());
        assert!(selected.more.is_empty());
    }
    // No one scope covers gate and core changes, so the two covering scopes run in turn.
    for files in [
        vec![
            "crates/adlc-gate/src/git.rs".into(),
            "crates/adlc-next/src/main.rs".into(),
        ],
        vec![
            "crates/adlc-gate/src/git.rs".into(),
            "crates/adlc-next/src/main.rs".into(),
            "docs/contract.md".into(),
        ],
    ] {
        let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
            .unwrap()
            .unwrap();
        assert_eq!(selected.command, CORE_AND_CONFORMANCE_COMMAND);
        assert_eq!(selected.more.len(), 1);
        assert_eq!(
            selected.more[0].command,
            "cargo nextest run --offline -p adlc-gate"
        );
    }
    // The OpenCode adapter has its own narrow scope, so no other entry covers its files. With a
    // file that only another entry covers, both commands run, in config order.
    for (case, files, commands) in [
        (
            "opencode file alone",
            vec!["adapters/opencode/undo.mjs"],
            vec![OPENCODE_COMMAND],
        ),
        (
            "opencode plugin, readme and tests",
            vec![
                "adapters/opencode/undo.mjs",
                "adapters/opencode/README.md",
                "adapters/opencode/test/failure-cause.test.mjs",
                "adapters/opencode/test/phased-budget.test.mjs",
            ],
            vec![OPENCODE_COMMAND],
        ),
        (
            "opencode file and a core file",
            vec![
                "adapters/opencode/undo.mjs",
                "crates/adlc-core/src/worktree.rs",
            ],
            vec![CORE_AND_CONFORMANCE_COMMAND, OPENCODE_COMMAND],
        ),
        (
            "opencode file and a contract change",
            vec!["adapters/opencode/index.ts", "docs/contract.md"],
            vec![CORE_AND_CONFORMANCE_COMMAND, OPENCODE_COMMAND],
        ),
        (
            "claude code adapter file alone",
            vec!["adapters/claude-code/hook.mjs"],
            vec![CORE_AND_CONFORMANCE_COMMAND],
        ),
        (
            "opencode file and a claude code file",
            vec![
                "adapters/opencode/undo.mjs",
                "adapters/claude-code/hook.mjs",
            ],
            vec![CORE_AND_CONFORMANCE_COMMAND, OPENCODE_COMMAND],
        ),
        (
            "an adapter folder without a scope",
            vec!["adapters/other/hook.mjs"],
            vec![full_command],
        ),
    ] {
        let files: Vec<String> = files.into_iter().map(String::from).collect();
        let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
            .unwrap()
            .unwrap();
        assert_eq!(selected.commands(), commands, "{case}");
    }
    assert!(
        static_checks(
            &root,
            adlc_packs::config::At::Worktree,
            adlc_packs::manifest::builtin().unwrap()
        )
        .unwrap()
        .is_empty()
    );

    let signing = adlc_evidence::signing_settings(&text).unwrap();
    assert!(matches!(signing.signer, Signer::Git));
    assert_eq!(
        format!("{:?}", signing.domain),
        r#"Some(Domain("mentimeter.com"))"#
    );

    let models = ModelsConfig::from_config_json(Some(&text)).unwrap();
    assert_eq!(
        models.families(),
        BTreeSet::from([
            "vmc/adlc-cheap".into(),
            "vmc/adlc-frontier".into(),
            "vmc/adlc-mid".into(),
            "vmc/adlc-prosecutor-contract".into(),
            "vmc/adlc-prosecutor-correctness".into(),
            "vmc/adlc-prosecutor-diff".into(),
            "vmc/adlc-prosecutor-security".into(),
            "vmc/adlc-prosecutor-tests".into(),
            "vmc/adlc-prosecutor-verifier".into(),
            "vmc/adlc-spec".into(),
        ])
    );
    let builder = resolve(&models, &Role::Builder);
    assert_eq!(builder.model.as_str(), "vmc/adlc-mid");
    let reviewer = resolve_reviewer(&models, &Role::Reviewer("correctness".into()), &builder);
    assert_eq!(reviewer.model.as_str(), "vmc/adlc-prosecutor-correctness");
    assert_eq!(reviewer.family, "vmc/adlc-prosecutor-correctness");
    assert!(!reviewer.same_family);

    adlc_review::config::parse(&value).unwrap();
    adlc_signals::RepoRules::from_config_json(Some(&text)).unwrap();
    assert!(
        adlc_paths::config::harness_owned(Some(&text))
            .unwrap()
            .is_empty()
    );

    let snapshot = support::scratch_repo("repo-config");
    std::fs::create_dir(snapshot.join(".adlc")).unwrap();
    std::fs::write(snapshot.join(".adlc/config.json"), &text).unwrap();
    for args in [
        vec!["add", ".adlc/config.json"],
        vec!["commit", "--quiet", "-m", "Repository config fixture"],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .current_dir(&snapshot)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let policy = adlc_gate::policy::BasePolicy::read(&snapshot, "HEAD", None).unwrap();
    assert!(matches!(policy.signing.signer, Signer::Git));
    assert_eq!(
        format!("{:?}", policy.signing.domain),
        r#"Some(Domain("mentimeter.com"))"#
    );
}

const CORE_AND_CONFORMANCE_PATHS: &[&str] = &[
    "crates/adlc-conformance/**",
    "crates/adlc-core/**",
    "crates/adlc-next/**",
    "crates/adlc-schema/**",
    "adapters/claude-code/**",
    "conformance/vectors/*.jsonl",
    "conformance/vectors/adapter/**",
    "conformance/vectors/feedback/**",
    "conformance/vectors/learn/**",
    "docs/**",
];
const CORE_AND_CONFORMANCE_COMMAND: &str =
    "cargo nextest run --offline -p adlc-conformance -p adlc-core -p adlc-next -p adlc-schema";
const OPENCODE_PATHS: &[&str] = &["adapters/opencode/**"];
const VECTOR_FOLDERS: &[&str] = &[
    "evidence",
    "gate",
    "lint",
    "mutator",
    "packs",
    "path-rules",
    "planning",
    "retroactive",
    "review",
    "run-state",
    "signals",
    "signing",
    "test-first",
];
// The name filters select every test that reads a file under adapters/opencode/: the Node tests
// that `opencode_adapter` runs, the tests that start the plugin through its driver, and the tests
// that compare an installed plugin or skill with the adapter's files.
const OPENCODE_COMMAND: &str = "cargo nextest run --offline -p adlc-conformance -p adlc-next -- opencode_adapter:: opencode_lifecycle:: doctor_installs_then_reports_ok doctor_updates_a_stale_plugin report_skill adapter_driver_disables_repository_registration adapter_binary_missing adapter_opencode_";

#[test]
fn repository_core_and_contract_changes_use_core_and_conformance_tests() {
    assert_selected_test_command(
        &["crates/adlc-next/src/main.rs", "docs/contract.md"],
        CORE_AND_CONFORMANCE_COMMAND,
        Some(CORE_AND_CONFORMANCE_PATHS),
    );
}

#[test]
fn repository_conformance_and_contract_changes_use_core_and_conformance_tests() {
    assert_selected_test_command(
        &[
            "crates/adlc-conformance/tests/it/vectors.rs",
            "docs/contract.md",
        ],
        CORE_AND_CONFORMANCE_COMMAND,
        Some(CORE_AND_CONFORMANCE_PATHS),
    );
}

#[test]
fn repository_core_or_conformance_alone_runs_both_crates_tests() {
    for files in [
        &["crates/adlc-next/src/main.rs"][..],
        &["crates/adlc-conformance/src/vectors.rs"],
        &["docs/contract.md"],
        &["adapters/claude-code/hook.mjs"],
        &[
            "adapters/claude-code/hook.mjs",
            "crates/adlc-core/src/worktree.rs",
        ],
    ] {
        assert_selected_test_command(
            files,
            CORE_AND_CONFORMANCE_COMMAND,
            Some(CORE_AND_CONFORMANCE_PATHS),
        );
    }
}

#[test]
fn repository_contract_conformance_data_and_core_use_core_and_conformance_tests() {
    // Only the shared scope of adlc-next and adlc-core reads the adapter, feedback and learn vectors.
    assert_selected_test_command(
        &[
            "crates/adlc-next/src/main.rs",
            "crates/adlc-schema/src/lib.rs",
            "docs/contract.md",
            "conformance/vectors/adapter/dispatch.jsonl",
            "conformance/vectors/feedback/items.jsonl",
            "conformance/vectors/learn/retire.jsonl",
        ],
        CORE_AND_CONFORMANCE_COMMAND,
        Some(CORE_AND_CONFORMANCE_PATHS),
    );
}

#[test]
fn repository_contract_top_level_vectors_and_core_use_core_and_conformance_tests() {
    // Only the adlc-conformance walk reads vector files directly under conformance/vectors.
    assert_selected_test_command(
        &[
            "docs/contract.md",
            "conformance/vectors/x.jsonl",
            "crates/adlc-core/src/x.rs",
        ],
        CORE_AND_CONFORMANCE_COMMAND,
        Some(CORE_AND_CONFORMANCE_PATHS),
    );
}

#[test]
fn repository_vector_data_and_core_use_core_and_the_vector_scope_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".adlc/config.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let scopes = value["test"]["scopes"].as_array().unwrap();
    for (data, folder) in [
        ("conformance/vectors/evidence/scrub.jsonl", "evidence"),
        ("conformance/vectors/gate/practices.jsonl", "gate"),
        ("conformance/vectors/lint/rust.jsonl", "lint"),
        ("conformance/vectors/mutator/substitute.jsonl", "mutator"),
        ("conformance/vectors/packs/external-packs.jsonl", "packs"),
        ("conformance/vectors/path-rules/glob.jsonl", "path-rules"),
        (
            "conformance/vectors/planning/decision-links.jsonl",
            "planning",
        ),
        (
            "conformance/vectors/retroactive/base-proof.jsonl",
            "retroactive",
        ),
        ("conformance/vectors/review/reviewers.jsonl", "review"),
        ("conformance/vectors/run-state/stats.jsonl", "run-state"),
        ("conformance/vectors/signals/rules.jsonl", "signals"),
        ("conformance/vectors/signing/identity.jsonl", "signing"),
        (
            "conformance/vectors/test-first/test-data.jsonl",
            "test-first",
        ),
    ] {
        let paths = serde_json::json!([format!("conformance/vectors/{folder}/**")]);
        let scope = scopes
            .iter()
            .find(|scope| scope["paths"] == paths)
            .unwrap_or_else(|| panic!("missing scope for {folder}"));
        let command = scope["command"].as_str().unwrap();
        let selected = select_test_command(
            &root,
            adlc_packs::config::At::Worktree,
            &[
                "crates/adlc-next/src/main.rs".into(),
                "docs/contract.md".into(),
                data.into(),
            ],
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            selected.commands(),
            [CORE_AND_CONFORMANCE_COMMAND, command],
            "{data}"
        );
    }
    // Fixtures and documents outside test.scopes still run the full tests.
    for data in [
        "conformance/packs/rust/test-repo/src/lib.rs",
        "conformance/README.md",
    ] {
        assert_selected_test_command(
            &["crates/adlc-next/src/main.rs", "docs/contract.md", data],
            "cargo nextest run --workspace --offline",
            None,
        );
    }
}

#[test]
fn repository_gate_and_decision_changes_use_gate_tests() {
    assert_selected_test_command(
        &[
            "crates/adlc-gate/src/git.rs",
            "docs/decisions/0202-scoped-test-commands.md",
        ],
        "cargo nextest run --offline -p adlc-gate",
        Some(&["crates/adlc-gate/**", "docs/decisions/**"]),
    );
}

#[test]
fn repository_gate_and_contract_changes_use_gate_and_core_tests() {
    // No one scope covers both files: the core-and-conformance scope covers the
    // contract and the gate scope covers the gate, so both run in turn.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let selected = select_test_command(
        &root,
        adlc_packs::config::At::Worktree,
        &[
            "crates/adlc-gate/src/git.rs".into(),
            "docs/contract.md".into(),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(selected.command, CORE_AND_CONFORMANCE_COMMAND);
    assert_eq!(
        selected.paths,
        Some(
            CORE_AND_CONFORMANCE_PATHS
                .iter()
                .map(|path| (*path).to_owned())
                .collect()
        )
    );
    assert_eq!(selected.more.len(), 1);
    assert_eq!(
        selected.more[0].command,
        "cargo nextest run --offline -p adlc-gate"
    );
    assert_eq!(
        selected.more[0].paths,
        ["crates/adlc-gate/**", "docs/decisions/**"]
    );
    assert_eq!(
        selected.commands(),
        [
            CORE_AND_CONFORMANCE_COMMAND,
            "cargo nextest run --offline -p adlc-gate"
        ]
    );
}

fn assert_selected_test_command(files: &[&str], command: &str, paths: Option<&[&str]>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files: Vec<_> = files.iter().map(|file| (*file).to_owned()).collect();
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
        .unwrap()
        .unwrap();
    assert_eq!(selected.command, command);
    assert_eq!(
        selected.paths,
        paths.map(|paths| paths.iter().map(|path| (*path).to_owned()).collect())
    );
    assert!(selected.more.is_empty());
}
