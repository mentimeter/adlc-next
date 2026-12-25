//! Test result reuse across steps and trees (contract §11.1, "Test results reuse").
use crate::support;
use adlc_conformance::fixture::Scratch;
use adlc_conformance::repo as evidence_repo;
use adlc_packs::{
    changes,
    steps::{self, Ctx, Verdict},
    test_overlap,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const RUN: &str = "T-00000000000000000000000000";

/// A workspace with three Cargo packages: `beta` depends on `alpha`, and `gamma` depends on
/// nothing. The scopes run one fake `./cargo test -p <package>` command for each package.
struct Scenario {
    top: Scratch,
    state: PathBuf,
}

impl Scenario {
    fn new(label: &str, ci: bool) -> Self {
        let top = support::scratch(&format!("test-overlap-{label}"));
        for (path, text) in [
            (".gitignore", "/target\n"),
            (
                "Cargo.toml",
                "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
            ),
            (
                "crates/alpha/Cargo.toml",
                "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
            ),
            ("crates/alpha/src/lib.rs", "pub fn one() -> u8 { 1 }\n"),
            (
                "crates/beta/Cargo.toml",
                "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n\n[dependencies]\nalpha = { path = \"../alpha\" }\n",
            ),
            (
                "crates/beta/src/lib.rs",
                "pub fn two() -> u8 { alpha::one() + 1 }\n",
            ),
            (
                "crates/gamma/Cargo.toml",
                "[package]\nname = \"gamma\"\nversion = \"0.1.0\"\n",
            ),
            ("crates/gamma/src/lib.rs", "pub fn three() -> u8 { 3 }\n"),
        ] {
            write(&top, path, text);
        }
        let script = "#!/bin/sh\n\
            printf '%s\\n' \"$*\" >> .git/test-runs\n\
            if [ -f .git/cargo-fail ]; then\n\
              case \"$*\" in *\" -p alpha\"*) echo 'test alpha_case ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed'; exit 101;; esac\n\
            fi\n\
            if [ -f .git/cargo-writes ]; then\n\
              case \"$*\" in *\" -p alpha\"*) printf 'written\\n' > written.txt;; esac\n\
            fi\n\
            echo 'running 1 test'\n\
            echo 'test case ... ok'\n\
            echo 'test result: ok. 1 passed'\n\
            exit 0\n";
        evidence_repo::write_executable(&top.join("cargo"), script, 0o755);
        let mut config = json!({
            "test": {
                "command": "./cargo test --workspace --offline",
                "selection": "configured",
                "scopes": [
                    {"name":"alpha","paths":["crates/alpha/**"],"command":"./cargo test --offline -p alpha"},
                    {"name":"beta","paths":["crates/beta/**"],"command":"./cargo test --offline -p beta"},
                    {"name":"gamma","paths":["crates/gamma/**"],"command":"./cargo test --offline -p gamma"}
                ],
                "broadTests": if ci { "ci" } else { "local" }
            },
            "staticChecks": {"rust/check": "test -f Cargo.toml"}
        });
        if ci {
            config["test"]["ciChecks"] = json!(["tests"]);
        }
        write(&top, ".adlc/config.json", &config.to_string());
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["tests"] = json!({"required":false,"skipReason":"Synthetic scenario"});
        write(
            &top,
            &format!(".adlc/changes/{RUN}/ticket.json"),
            &ticket.to_string(),
        );
        write(
            &top,
            &format!(".adlc/changes/{RUN}/spec.md"),
            &format!(
                "# Checks\n\n## Intent\nVerify reuse.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `{}`\nCheck 2: `{}`\n",
                support::file_check("Cargo.toml"),
                support::file_check(".adlc/config.json")
            ),
        );
        support::commit(&top);
        let state = top.join(".git/adlc-next/runs").join(RUN);
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        adlc_packs::test_record::accept_planner_ticket(&top, RUN, &state).unwrap();
        let s = Self { top, state };
        assert_eq!(steps::prepare_without_test_first(&s.ctx()), Verdict::Pass);
        s
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            top: &self.top,
            run: RUN,
            folder: RUN,
            run_dir: &self.state,
            deadline: std::time::Instant::now() + steps::STEP_BUDGET,
            tests_required: false,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        }
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            write(&self.top, path, text);
        }
        support::commit(&self.top);
    }

    fn clear_runs(&self) {
        let _ = std::fs::remove_file(self.top.join(".git/test-runs"));
    }

    fn runs(&self) -> Vec<String> {
        std::fs::read_to_string(self.top.join(".git/test-runs"))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn packages_running(&self) -> Vec<&'static str> {
        ["alpha", "beta", "gamma"]
            .into_iter()
            .filter(|package| {
                self.runs()
                    .iter()
                    .any(|line| line.contains(&format!("-p {package}")))
            })
            .collect()
    }

    fn build(&self) -> Verdict {
        steps::build(&self.ctx())
    }

    fn head_tree(&self) -> String {
        support::git(&self.top, &["rev-parse", "HEAD^{tree}"])
    }
}

fn write(top: &Path, path: &str, text: &str) {
    let target = top.join(path);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, text).unwrap();
}

#[cfg(unix)]
#[test]
fn reuse_follows_the_files_a_command_reads() {
    const FILE: &str = "packs/test-results-reuse.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/packs/test-results-reuse.jsonl"),
    )
    .expect("read test-results-reuse vectors");
    assert!(!cases.is_empty(), "add vectors to {FILE}");
    let mut failures = Vec::new();
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let s = Scenario::new(
            &format!("rows-{}", case.id().replace('.', "-")),
            case.value["ci"].as_bool().unwrap(),
        );
        s.commit(&[
            ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
            ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
        ]);
        assert_eq!(s.build(), Verdict::Pass, "{}", case.at());
        assert_eq!(s.packages_running(), vec!["alpha", "beta"], "{}", case.at());
        let first_tree = s.head_tree();
        if let Some(change) = case.value.get("change") {
            s.commit(&[(
                change["path"].as_str().unwrap(),
                change["text"].as_str().unwrap(),
            )]);
        }
        s.clear_runs();
        assert_eq!(s.build(), Verdict::Pass, "{}", case.at());
        let expected: Vec<&str> = case.value["expect"]["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|package| package.as_str().unwrap())
            .collect();
        let reused_beta = case.value["expect"]["reusedBeta"].as_bool().unwrap();
        if s.packages_running() != expected {
            failures.push(format!(
                "{}: ran {:?}, expected {expected:?}",
                case.at(),
                s.packages_running()
            ));
        }
        let evidence = test_overlap::reused(&s.state, "build").unwrap();
        let should_name_evidence = reused_beta || expected.is_empty();
        if evidence.is_some() != should_name_evidence {
            failures.push(format!("{}: reused evidence is {evidence:?}", case.at()));
            continue;
        }
        if let Some(evidence) = evidence {
            let named: Vec<&str> = evidence["commands"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|entry| entry["command"].as_str())
                .collect();
            if named.iter().any(|command| command.contains("-p beta")) != reused_beta {
                failures.push(format!("{}: evidence {evidence}", case.at()));
            }
            for entry in evidence["commands"].as_array().unwrap() {
                if entry["result"] != "pass"
                    || entry["step"] != "build"
                    || !entry["ms"].is_u64()
                    || entry["tree"].as_str().is_none_or(|tree| tree.len() != 40)
                {
                    failures.push(format!("{}: evidence entry {entry}", case.at()));
                }
                if entry["command"].as_str().unwrap().contains("-p beta")
                    && entry["tree"] != first_tree.as_str()
                {
                    failures.push(format!(
                        "{}: beta names tree {}, not the tree it ran on {first_tree}",
                        case.at(),
                        entry["tree"]
                    ));
                }
            }
            if evidence["tree"] != s.head_tree() {
                failures.push(format!(
                    "{}: evidence tree is the statement's own tree",
                    case.at()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
#[test]
fn a_failed_round_keeps_the_passing_results_of_its_other_commands() {
    let s = Scenario::new("failed-round", false);
    s.commit(&[
        ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
        ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
    ]);
    std::fs::write(s.top.join(".git/cargo-fail"), "").unwrap();
    assert!(matches!(s.build(), Verdict::NotReady { .. }), "alpha fails");
    assert_eq!(s.packages_running(), vec!["alpha", "beta"]);
    std::fs::remove_file(s.top.join(".git/cargo-fail")).unwrap();
    s.clear_runs();
    assert_eq!(s.build(), Verdict::Pass);
    assert_eq!(
        s.packages_running(),
        vec!["alpha"],
        "beta keeps its passing result from the failed round"
    );
    let evidence = test_overlap::reused(&s.state, "build").unwrap().unwrap();
    assert!(
        evidence["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["command"].as_str().unwrap().contains("-p beta")),
        "{evidence}"
    );
}

#[cfg(unix)]
#[test]
fn local_mode_reuses_only_the_same_tree() {
    let s = Scenario::new("local-tree", false);
    s.commit(&[
        ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
        ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
    ]);
    assert_eq!(s.build(), Verdict::Pass);
    assert_eq!(s.packages_running(), vec!["alpha", "beta"]);
    s.clear_runs();
    assert_eq!(s.build(), Verdict::Pass);
    assert!(s.packages_running().is_empty(), "the same tree reuses both");
    s.commit(&[(
        "crates/alpha/tests/a.rs",
        "#[test]\nfn case() { assert!(true); }\n",
    )]);
    s.clear_runs();
    assert_eq!(s.build(), Verdict::Pass);
    assert_eq!(
        s.packages_running(),
        vec!["alpha", "beta"],
        "local mode reuses nothing on a moved tree"
    );
}

#[cfg(unix)]
#[test]
fn a_damaged_or_oversized_ledger_is_ignored() {
    enum Damage {
        Text(String),
        Link,
        Folder,
    }
    let cases = [
        ("garbage", Damage::Text("not json".to_owned())),
        (
            "wrong schema",
            Damage::Text(json!({"schema":"adlc.test-overlap/9","entries":[]}).to_string()),
        ),
        (
            "bad entry",
            Damage::Text(
                json!({"schema":"adlc.test-overlap/1","entries":[{"commandKey":"x"}]}).to_string(),
            ),
        ),
        (
            "oversized",
            Damage::Text(" ".repeat((1024 * 1024 + 1) as usize)),
        ),
        ("a link", Damage::Link),
        ("a folder", Damage::Folder),
    ];
    for (name, damage) in cases {
        let s = Scenario::new(&format!("damage-{}", name.replace(' ', "-")), false);
        s.commit(&[
            ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
            ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
        ]);
        assert_eq!(s.build(), Verdict::Pass, "{name}");
        let path = s.state.join("test-overlap.json");
        match damage {
            Damage::Text(text) => std::fs::write(&path, text).unwrap(),
            Damage::Link => {
                let target = s.state.join("ledger-target.json");
                std::fs::rename(&path, &target).unwrap();
                std::os::unix::fs::symlink(&target, &path).unwrap();
            }
            Damage::Folder => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
        }
        s.clear_runs();
        assert_eq!(s.build(), Verdict::Pass, "{name}");
        assert_eq!(s.packages_running(), vec!["alpha", "beta"], "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_build_file_config_or_uncovered_file_reruns_the_round() {
    for (name, path, text) in [
        ("a build file", "Cargo.toml", None),
        ("the config", ".adlc/config.json", None),
        (
            "an uncovered code file",
            "notes/notes.rs",
            Some("// Notes.\n"),
        ),
    ] {
        let s = Scenario::new(&format!("global-{}", name.replace(' ', "-")), true);
        s.commit(&[
            ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
            ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
        ]);
        assert_eq!(s.build(), Verdict::Pass, "{name}");
        let original = match path {
            "Cargo.toml" => std::fs::read_to_string(s.top.join(path)).unwrap(),
            ".adlc/config.json" => std::fs::read_to_string(s.top.join(path)).unwrap(),
            _ => String::new(),
        };
        let changed = match path {
            "Cargo.toml" => format!("{original}# A comment.\n"),
            ".adlc/config.json" => original.replace("\"configured\"", "\"configured\" "),
            _ => text.unwrap().to_owned(),
        };
        s.commit(&[(path, &changed)]);
        s.clear_runs();
        assert_eq!(s.build(), Verdict::Pass, "{name}");
        let whole = s.runs().iter().any(|line| line.contains("--workspace"));
        assert!(
            whole || s.packages_running() == ["alpha", "beta"],
            "{name}: every package runs: {:?}",
            s.runs()
        );
    }
}

#[cfg(unix)]
#[test]
fn a_ci_quick_rerun_leaves_a_result_for_build() {
    let s = Scenario::new("ci-review", true);
    s.commit(&[
        ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
        ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
    ]);
    assert_eq!(s.build(), Verdict::Pass);
    let first_tree = s.head_tree();
    s.commit(&[(
        "crates/alpha/tests/a.rs",
        "#[test]\nfn case() { assert!(true); }\n",
    )]);
    let second_tree = s.head_tree();
    s.clear_runs();
    let alpha = "./cargo test --offline -p alpha --test a";
    steps::review_tests(&s.ctx(), "review", &[alpha.to_owned()]).unwrap();
    assert_eq!(s.packages_running(), vec!["alpha"]);
    s.clear_runs();
    assert_eq!(s.build(), Verdict::Pass);
    assert!(
        s.packages_running().is_empty(),
        "build reuses the result that the quick rerun recorded"
    );
    let evidence = test_overlap::reused(&s.state, "build").unwrap().unwrap();
    let commands = evidence["commands"].as_array().unwrap();
    let alpha = commands
        .iter()
        .find(|entry| entry["command"] == alpha)
        .expect("alpha result reused");
    assert_eq!(alpha["step"], "review");
    assert_eq!(alpha["tree"], second_tree);
    let beta = commands
        .iter()
        .find(|entry| entry["command"].as_str().unwrap().contains("-p beta"))
        .expect("beta result reused");
    assert_eq!(beta["step"], "build");
    assert_eq!(beta["tree"], first_tree);
    assert_eq!(evidence["tree"], second_tree);
}

#[cfg(unix)]
#[test]
fn done_when_checks_always_run_again() {
    let s = Scenario::new("checks-rerun", false);
    s.commit(&[
        ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
        ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
    ]);
    assert_eq!(s.build(), Verdict::Pass);
    s.clear_runs();
    let (verdict, recorded) = adlc_packs::trace::recording(|| s.build());
    assert_eq!(verdict, Verdict::Pass);
    assert!(s.packages_running().is_empty(), "the test commands reuse");
    for id in ["check-1", "check-2"] {
        assert!(
            recorded.commands.iter().any(|command| command["id"] == id),
            "the check runs again: {:?}",
            recorded.commands
        );
    }
}

#[cfg(unix)]
#[test]
fn a_command_that_changes_the_tree_records_no_entry() {
    let s = Scenario::new("changed-tree", false);
    s.commit(&[
        ("crates/alpha/tests/a.rs", "#[test]\nfn case() {}\n"),
        ("crates/beta/tests/b.rs", "#[test]\nfn case() {}\n"),
    ]);
    std::fs::write(s.top.join(".git/cargo-writes"), "").unwrap();
    assert!(matches!(s.build(), Verdict::NotReady { .. }));
    let ledger: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("test-overlap.json")).unwrap()).unwrap();
    let keys: Vec<&str> = ledger["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["commandKey"].as_str())
        .collect();
    assert!(
        !keys.contains(
            &adlc_packs::command::running::key("./cargo test --offline -p alpha").as_str()
        ),
        "the command that changed the tree recorded no entry: {ledger}"
    );
    assert!(
        keys.contains(
            &adlc_packs::command::running::key("./cargo test --offline -p beta").as_str()
        ),
        "the other command kept its entry: {ledger}"
    );
}
