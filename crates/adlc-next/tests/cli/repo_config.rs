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
        ".github/workflows/**",
        ".github/actions/**",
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
    for (name, paths, command) in [
        ("root config files", ROOT_CONFIG_PATHS, ROOT_CONFIG_COMMAND),
        ("root tests", ROOT_TESTS_PATHS, ROOT_TESTS_COMMAND),
        (
            "root build and lint config",
            ROOT_BUILD_CONFIG_PATHS,
            ROOT_BUILD_CONFIG_COMMAND,
        ),
        ("TypeScript config", TSCONFIG_PATHS, TSCONFIG_COMMAND),
        (
            "OpenChamber extension tests",
            OPENCHAMBER_PATHS,
            OPENCHAMBER_COMMAND,
        ),
        ("npm release tests", RELEASE_NPM_PATHS, RELEASE_NPM_COMMAND),
    ] {
        let matching: Vec<_> = scopes
            .iter()
            .filter(|scope| scope["paths"] == serde_json::json!(paths))
            .collect();
        assert_eq!(matching.len(), 1, "expected exactly one scope for {name}");
        assert_eq!(matching[0]["command"], command, "{name}");
    }
    // Every configured command splits into words with the command runner's rules. Quoted
    // arguments are literal, so a quoted glob such as a Node test pattern is allowed.
    adlc_packs::config::check_repo_test_settings(&root).unwrap();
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
    // scope belongs to exactly one crate. The scripts scope, the four root config scopes, the
    // Node and Bun test scopes, the docs scope, the OpenCode adapter scope and each vector
    // folder scope belong to no crate.
    assert_eq!(scopes.len(), crates.len() + VECTOR_FOLDERS.len() + 6);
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
        "expected exactly one scope for adlc, adlc-conformance, adlc-next and adlc-schema"
    );
    assert_eq!(shared[0]["command"], CORE_AND_CONFORMANCE_COMMAND);
    let docs: Vec<_> = scopes
        .iter()
        .filter(|scope| scope["paths"] == serde_json::json!(DOCS_PATHS))
        .collect();
    assert_eq!(docs.len(), 1, "expected exactly one scope for docs");
    assert_eq!(docs[0]["command"], DOCS_COMMAND);
    assert!(
        adlc::doctor::non_code_scope_lines(&root).is_empty(),
        "doctor must not warn about this repository's test.scopes"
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
            "adlc" | "adlc-conformance" | "adlc-next" | "adlc-schema"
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
    "crates/adlc/**",
    "crates/adlc-next/**",
    "crates/adlc-schema/**",
    "adapters/claude-code/**",
    "conformance/vectors/*.jsonl",
    "conformance/vectors/adapter/**",
    "conformance/vectors/feedback/**",
    "conformance/vectors/learn/**",
];
const CORE_AND_CONFORMANCE_COMMAND: &str =
    "cargo nextest run --offline -p adlc-conformance -p adlc -p adlc-next -p adlc-schema";
const DOCS_PATHS: &[&str] = &["docs/*"];
const DOCS_COMMAND: &str = "cargo nextest run --offline -p adlc-conformance -p adlc-packs -- --exact rule_pack_vectors::contract_lists_every_built_in_rule_pack vectors::cited_sections_exist_in_the_contract";
const OPENCODE_PATHS: &[&str] = &["adapters/opencode/**"];
const OPENCHAMBER_PATHS: &[&str] = &["apps/openchamber/**"];
const OPENCHAMBER_COMMAND: &str = "bun test apps/openchamber/test";
const RELEASE_NPM_PATHS: &[&str] = &["release/npm/**"];
const RELEASE_NPM_COMMAND: &str = "node --test 'release/npm/test/*.test.mjs'";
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

const FULL_COMMAND: &str = "cargo nextest run --workspace --offline";
const GATE_COMMAND: &str = "cargo nextest run --offline -p adlc-gate";
const NODE_COMMAND: &str = "node .github/scripts/run-tests.ts";
const GATE_PATHS: &[&str] = &["crates/adlc-gate/**", "docs/decisions/**"];
const SCRIPTS_PATHS: &[&str] = &[
    ".github/scripts/**",
    ".github/workflows/**",
    ".github/actions/**",
    ".github/ISSUE_TEMPLATE/**",
    "CONTRIBUTING.md",
    "install.sh",
];
const ROOT_CONFIG_PATHS: &[&str] = &[".config/nextest.toml", "Cargo.toml"];
const ROOT_CONFIG_COMMAND: &str = "node .github/scripts/run-tests.ts";
const ROOT_TESTS_PATHS: &[&str] = &["Cargo.lock", "package.json"];
const ROOT_TESTS_COMMAND: &str = "cargo nextest run --offline -p adlc-mutator -p adlc-next -- --exact language_free::engine_and_pack_loader_have_no_language_specific_code doctor_checks::node_check_uses_the_rule_of_the_tests";
const ROOT_BUILD_CONFIG_PATHS: &[&str] =
    &[".cargo/config.toml", "clippy.toml", "rust-toolchain.toml"];
const ROOT_BUILD_CONFIG_COMMAND: &str = "cargo clippy --offline --all-targets -- -D warnings";
const TSCONFIG_PATHS: &[&str] = &["tsconfig.json"];
const TSCONFIG_COMMAND: &str = "node node_modules/typescript/bin/tsc --noEmit";

struct ExpectedMore {
    command: &'static str,
    paths: Option<&'static [&'static str]>,
}

struct SelectionCase {
    name: &'static str,
    files: &'static [&'static str],
    command: &'static str,
    paths: Option<&'static [&'static str]>,
    more: &'static [ExpectedMore],
}

const NO_MORE: &[ExpectedMore] = &[];
const GATE_MORE: &[ExpectedMore] = &[ExpectedMore {
    command: GATE_COMMAND,
    paths: Some(GATE_PATHS),
}];
const OPENCODE_MORE: &[ExpectedMore] = &[ExpectedMore {
    command: OPENCODE_COMMAND,
    paths: Some(OPENCODE_PATHS),
}];
const DOCS_MORE: &[ExpectedMore] = &[ExpectedMore {
    command: DOCS_COMMAND,
    paths: Some(DOCS_PATHS),
}];

#[test]
fn repository_changed_files_select_the_expected_test_commands() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".adlc/config.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let scopes = value["test"]["scopes"].as_array().unwrap();

    let cases: &[SelectionCase] = &[
        SelectionCase {
            name: "gate source and test",
            files: &[
                "crates/adlc-gate/src/git.rs",
                "crates/adlc-gate/tests/gate.rs",
            ],
            command: GATE_COMMAND,
            paths: Some(GATE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "gate source and decision record",
            files: &[
                "crates/adlc-gate/src/git.rs",
                "docs/decisions/0202-scoped-test-commands.md",
            ],
            command: GATE_COMMAND,
            paths: Some(GATE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "scripts files",
            files: &[
                ".github/scripts/pr-intake.ts",
                ".github/scripts/pr-intake.test.ts",
                ".github/workflows/pr-intake.yml",
                ".github/workflows/platforms.yml",
                ".github/actions/rust-setup/action.yml",
                ".github/ISSUE_TEMPLATE/bug_report.yml",
                "CONTRIBUTING.md",
                "install.sh",
            ],
            command: NODE_COMMAND,
            paths: Some(SCRIPTS_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "install script",
            files: &["install.sh"],
            command: NODE_COMMAND,
            paths: Some(SCRIPTS_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "ci workflow",
            files: &[".github/workflows/ci.yml"],
            command: NODE_COMMAND,
            paths: Some(SCRIPTS_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "platform workflow",
            files: &[".github/workflows/platforms.yml"],
            command: NODE_COMMAND,
            paths: Some(SCRIPTS_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "workspace manifest",
            files: &["Cargo.toml"],
            command: ROOT_CONFIG_COMMAND,
            paths: Some(ROOT_CONFIG_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "nextest config",
            files: &[".config/nextest.toml"],
            command: ROOT_CONFIG_COMMAND,
            paths: Some(ROOT_CONFIG_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "cargo lockfile and package manifest",
            files: &["Cargo.lock", "package.json"],
            command: ROOT_TESTS_COMMAND,
            paths: Some(ROOT_TESTS_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "root build and lint config",
            files: &[".cargo/config.toml", "clippy.toml", "rust-toolchain.toml"],
            command: ROOT_BUILD_CONFIG_COMMAND,
            paths: Some(ROOT_BUILD_CONFIG_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "TypeScript config",
            files: &["tsconfig.json"],
            command: TSCONFIG_COMMAND,
            paths: Some(TSCONFIG_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "OpenChamber extension source and test",
            files: &[
                "apps/openchamber/kit/card.ts",
                "apps/openchamber/test/kit.test.ts",
            ],
            command: OPENCHAMBER_COMMAND,
            paths: Some(OPENCHAMBER_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "npm release test",
            files: &["release/npm/test/launcher.test.mjs"],
            command: RELEASE_NPM_COMMAND,
            paths: Some(RELEASE_NPM_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "repository config",
            files: &[".adlc/config.json"],
            command: FULL_COMMAND,
            paths: None,
            more: NO_MORE,
        },
        SelectionCase {
            name: "core main, contract and config",
            files: &[
                "crates/adlc-next/src/main.rs",
                "docs/contract.md",
                ".adlc/config.json",
            ],
            command: FULL_COMMAND,
            paths: None,
            more: NO_MORE,
        },
        SelectionCase {
            name: "gate and core",
            files: &[
                "crates/adlc-gate/src/git.rs",
                "crates/adlc-next/src/main.rs",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: GATE_MORE,
        },
        SelectionCase {
            name: "gate, core and contract",
            files: &[
                "crates/adlc-gate/src/git.rs",
                "crates/adlc-next/src/main.rs",
                "docs/contract.md",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: &[
                ExpectedMore {
                    command: DOCS_COMMAND,
                    paths: Some(DOCS_PATHS),
                },
                ExpectedMore {
                    command: GATE_COMMAND,
                    paths: Some(GATE_PATHS),
                },
            ],
        },
        SelectionCase {
            name: "gate and contract",
            files: &["crates/adlc-gate/src/git.rs", "docs/contract.md"],
            command: DOCS_COMMAND,
            paths: Some(DOCS_PATHS),
            more: GATE_MORE,
        },
        SelectionCase {
            name: "opencode file alone",
            files: &["adapters/opencode/undo.mjs"],
            command: OPENCODE_COMMAND,
            paths: Some(OPENCODE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "opencode plugin, readme and tests",
            files: &[
                "adapters/opencode/undo.mjs",
                "adapters/opencode/README.md",
                "adapters/opencode/test/failure-cause.test.mjs",
                "adapters/opencode/test/phased-budget.test.mjs",
            ],
            command: OPENCODE_COMMAND,
            paths: Some(OPENCODE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "opencode file and a core file",
            files: &["adapters/opencode/undo.mjs", "crates/adlc/src/worktree.rs"],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: OPENCODE_MORE,
        },
        SelectionCase {
            name: "opencode file and a contract change",
            files: &["adapters/opencode/index.ts", "docs/contract.md"],
            command: DOCS_COMMAND,
            paths: Some(DOCS_PATHS),
            more: OPENCODE_MORE,
        },
        SelectionCase {
            name: "claude code adapter file alone",
            files: &["adapters/claude-code/hook.mjs"],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "opencode file and a claude code file",
            files: &[
                "adapters/opencode/undo.mjs",
                "adapters/claude-code/hook.mjs",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: OPENCODE_MORE,
        },
        SelectionCase {
            name: "an adapter folder without a scope",
            files: &["adapters/other/hook.mjs"],
            command: FULL_COMMAND,
            paths: None,
            more: NO_MORE,
        },
        SelectionCase {
            name: "core main and contract",
            files: &["crates/adlc-next/src/main.rs", "docs/contract.md"],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: DOCS_MORE,
        },
        SelectionCase {
            name: "conformance test and contract",
            files: &[
                "crates/adlc-conformance/tests/it/vectors.rs",
                "docs/contract.md",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: DOCS_MORE,
        },
        SelectionCase {
            name: "core main alone",
            files: &["crates/adlc-next/src/main.rs"],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "conformance source alone",
            files: &["crates/adlc-conformance/src/vectors.rs"],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "contract alone",
            files: &["docs/contract.md"],
            command: DOCS_COMMAND,
            paths: Some(DOCS_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "claude code adapter and core file",
            files: &[
                "adapters/claude-code/hook.mjs",
                "crates/adlc/src/worktree.rs",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: NO_MORE,
        },
        SelectionCase {
            name: "contract, schema, adapter, feedback and learn vectors",
            files: &[
                "crates/adlc-next/src/main.rs",
                "crates/adlc-schema/src/lib.rs",
                "docs/contract.md",
                "conformance/vectors/adapter/dispatch.jsonl",
                "conformance/vectors/feedback/items.jsonl",
                "conformance/vectors/learn/retire.jsonl",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: DOCS_MORE,
        },
        SelectionCase {
            name: "contract, top-level vector and core",
            files: &[
                "docs/contract.md",
                "conformance/vectors/x.jsonl",
                "crates/adlc/src/x.rs",
            ],
            command: CORE_AND_CONFORMANCE_COMMAND,
            paths: Some(CORE_AND_CONFORMANCE_PATHS),
            more: DOCS_MORE,
        },
    ];
    for case in cases {
        let files: Vec<String> = case.files.iter().map(|file| (*file).to_owned()).collect();
        let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
            .unwrap()
            .unwrap();
        assert_eq!(selected.command, case.command, "{}", case.name);
        let paths: Option<Vec<String>> = case
            .paths
            .map(|paths| paths.iter().map(|path| (*path).to_owned()).collect());
        assert_eq!(selected.paths, paths, "{}", case.name);
        assert_eq!(selected.more.len(), case.more.len(), "{}", case.name);
        for (selected_more, expected_more) in selected.more.iter().zip(case.more) {
            assert_eq!(
                selected_more.command, expected_more.command,
                "{}",
                case.name
            );
            let paths: Option<Vec<String>> = expected_more
                .paths
                .map(|paths| paths.iter().map(|path| (*path).to_owned()).collect());
            assert_eq!(Some(selected_more.paths.clone()), paths, "{}", case.name);
        }
        let mut commands = vec![case.command];
        commands.extend(case.more.iter().map(|more| more.command));
        assert_eq!(selected.commands(), commands, "{}", case.name);
    }

    // Vector data runs the shared core scope and the scope of its folder.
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
            [CORE_AND_CONFORMANCE_COMMAND, DOCS_COMMAND, command],
            "{data}"
        );
    }
    // Fixtures and documents outside test.scopes still run the full tests.
    for data in [
        "conformance/packs/rust/test-repo/src/lib.rs",
        "conformance/README.md",
    ] {
        assert_selected_test_command(
            data,
            &["crates/adlc-next/src/main.rs", "docs/contract.md", data],
            FULL_COMMAND,
            None,
        );
    }

    // A change to an inline test module in the library and a shared test file that an
    // integration test includes by path narrows to both targets without a whole suite.
    let changed = [
        "crates/adlc/src/session_title.rs".to_string(),
        "crates/adlc-next/tests/support/builder_session.rs".to_string(),
    ];
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &changed)
        .unwrap()
        .unwrap();
    let narrowed = adlc_packs::test_targets::for_changed_tests(&root, &selected, &changed);
    assert_eq!(
        narrowed.command,
        "cargo nextest run --offline -p adlc-conformance -p adlc -p adlc-next -p adlc-schema -E 'package(=adlc) & (kind(=lib) | kind(=proc-macro)) & (test(/^session_title::/)) | package(=adlc-next) & kind(=test) & binary(=lifecycle) & (test(/^full_lifecycle::/))'",
        "inline module and shared file"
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
        "cargo nextest run --offline -p adlc-packs -E 'package(=adlc-packs) & (kind(=lib) | kind(=proc-macro)) & (test(/^hostile_config_unit::/))'",
        "shared included test file"
    );
    // A Node or Bun test file narrows its scope to the changed test file and records no
    // fallback.
    for (files, expected) in [
        (
            vec!["release/npm/test/launcher.test.mjs".to_string()],
            "node --test ./release/npm/test/launcher.test.mjs",
        ),
        (
            vec!["apps/openchamber/test/kit.test.ts".to_string()],
            "bun test ./apps/openchamber/test/kit.test.ts",
        ),
    ] {
        let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
            .unwrap()
            .unwrap();
        let (narrowed, trace) = adlc_packs::trace::recording(|| {
            adlc_packs::test_targets::for_changed_tests(&root, &selected, &files)
        });
        assert_eq!(narrowed.command, expected, "{files:?}");
        assert!(
            trace.narrow_fallbacks.is_empty(),
            "{files:?}: {:?}",
            trace.narrow_fallbacks
        );
    }
    let changed = ["crates/adlc-next/tests/lifecycle/worktree.rs".to_string()];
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
            "cargo nextest run --offline -p adlc-conformance -p adlc -p adlc-next -p adlc-schema -E 'package(=adlc-next) & kind(=test) & binary(=lifecycle) & (test(/^{module}::/))'"
        ),
        "narrowed adlc-next integration test"
    );
    // A shared helper runs only the targets whose main.rs includes it.
    let helper = "existing_steps";
    let changed = [format!("crates/adlc-next/tests/support/{helper}.rs")];
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &changed)
        .unwrap()
        .unwrap();
    let narrowed = adlc_packs::test_targets::for_changed_tests(&root, &selected, &changed);
    assert_eq!(
        narrowed.command,
        format!(
            "{CORE_AND_CONFORMANCE_COMMAND} -E 'package(=adlc-next) & kind(=test) & binary(=passes_gate) | package(=adlc-next) & kind(=test) & binary(=retroactive) | package(=adlc-next) & kind(=test) & binary(=signals)'"
        ),
        "a shared helper runs only the targets that include it"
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
}

fn assert_selected_test_command(row: &str, files: &[&str], command: &str, paths: Option<&[&str]>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files: Vec<_> = files.iter().map(|file| (*file).to_owned()).collect();
    let selected = select_test_command(&root, adlc_packs::config::At::Worktree, &files)
        .unwrap()
        .unwrap();
    assert_eq!(selected.command, command, "{row}");
    assert_eq!(
        selected.paths,
        paths.map(|paths| paths.iter().map(|path| (*path).to_owned()).collect()),
        "{row}"
    );
    assert!(selected.more.is_empty(), "{row}");
}
