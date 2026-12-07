//! The contract states the `test-setup-change` rules, and the rules hold for each file and
//! setting that it names (contract §5, "`test-setup-change`").
use adlc_conformance::vectors;
use adlc_signals::{Diff, FileChange, RepoRules, SignalId, SignalSet, Status, diff_rules};
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

fn modified(path: &str, old: &str, new: &str) -> FileChange {
    FileChange {
        path: path.into(),
        status: Status::Modified,
        old: Some(old.into()),
        new: Some(new.into()),
        binary: false,
        mode_changed: false,
        symlink_changed: false,
        old_link: false,
        new_link: false,
        generated: false,
    }
}

fn signals(files: Vec<FileChange>) -> SignalSet {
    let diff = Diff {
        files,
        base_links: vec![],
        base_rule_imports: vec![],
    };
    let mut signals = SignalSet::default();
    signals.merge(diff_rules(&diff, &RepoRules::default()).raised);
    signals
}

#[test]
fn contract_states_the_test_setup_rules() {
    let contract = contract();
    for text in [
        "| `test-setup-change` | `review` with reviewer `tests` |",
        "#### `test-setup-change`",
        "It refuses nothing and drops no step.",
        "The core and the gate compute the signal from the diff alone. So the gate needs no run state.",
        "A changed dependency version raises only `dependency-change`.",
        "A deleted or renamed file counts. A new file counts only when it holds one of the settings.",
        "So the rule needs no list of frozen files.",
        "A module's file that the diff deletes does not count.",
        "raises `test-setup-change` (§5), which adds the\n`tests` reviewer.",
    ] {
        assert!(contract.contains(text), "the contract must say {text}");
    }
}

#[test]
fn each_file_and_setting_that_the_contract_names_raises_the_signal() {
    let contract = contract();
    let start = contract.find("#### `test-setup-change`").unwrap();
    let section = &contract[start..];
    let section = &section[..section.find("#### Generated files").unwrap()];
    let manifest =
        "[package]\nname = \"app\"\n\n[lib]\nname = \"app\"\n\n[workspace]\nresolver = \"2\"\n";
    let cargo = |named: &str, from: &str, to: &str| {
        assert!(section.contains(named), "the contract must name {named}");
        let new = manifest.replacen(from, to, 1);
        assert_ne!(new, manifest, "{named}");
        modified("Cargo.toml", manifest, &new)
    };
    let whole = |named: &str, path: &str| {
        assert!(section.contains(named), "the contract must name {named}");
        modified(path, "a\n", "b\n")
    };
    let package = |named: &str| {
        assert!(section.contains(named), "the contract must name {named}");
        let key = named.trim_matches('`');
        modified(
            "package.json",
            "{\"name\":\"app\"}\n",
            &format!("{{\"name\":\"app\",\"{key}\":{{}}}}\n"),
        )
    };
    let lib = "[lib]\nname = \"app\"\n";
    let workspace = "resolver = \"2\"\n";
    for file in [
        cargo(
            "`[[test]]`",
            lib,
            "[lib]\nname = \"app\"\n\n[[test]]\nname = \"it\"\n",
        ),
        cargo(
            "`autotests`",
            "name = \"app\"\n\n[lib]",
            "name = \"app\"\nautotests = false\n\n[lib]",
        ),
        cargo(
            "`test` or `harness`",
            lib,
            "[lib]\nname = \"app\"\ntest = false\n",
        ),
        cargo(
            "`test` or `harness`",
            lib,
            "[lib]\nname = \"app\"\nharness = false\n",
        ),
        cargo(
            "`[[bin]]`",
            lib,
            "[lib]\nname = \"app\"\n\n[[bin]]\nname = \"b\"\ntest = false\n",
        ),
        cargo(
            "`[[example]]`",
            lib,
            "[lib]\nname = \"app\"\n\n[[example]]\nname = \"e\"\ntest = true\n",
        ),
        cargo(
            "`[[bench]]`",
            lib,
            "[lib]\nname = \"app\"\n\n[[bench]]\nname = \"b\"\nharness = false\n",
        ),
        cargo(
            "`members`",
            workspace,
            "resolver = \"2\"\nmembers = [\"a\"]\n",
        ),
        cargo(
            "`exclude`",
            workspace,
            "resolver = \"2\"\nexclude = [\"a\"]\n",
        ),
        cargo(
            "`default-members`",
            workspace,
            "resolver = \"2\"\ndefault-members = [\"a\"]\n",
        ),
        cargo(
            "`lib = { test = false }`",
            "[package]",
            "lib = { test = false }\n[package]",
        ),
        cargo("`lib.test`", "[package]", "lib.test = false\n[package]"),
        whole("`.cargo/config.toml`", "crates/a/.cargo/config.toml"),
        whole("`.cargo/config`", ".cargo/config"),
        whole("`vitest.config.`", "web/vitest.config.ts"),
        whole("`vitest.workspace.`", "vitest.workspace.ts"),
        whole("`jest.config.`", "web/jest.config.js"),
        package("`scripts`"),
        package("`jest`"),
        package("`vitest`"),
    ] {
        let path = file.path.clone();
        let new = file.new.clone().unwrap();
        let signals = signals(vec![file]);
        assert!(
            signals.contains(SignalId::TestSetupChange),
            "{path}: {new}: {:?}",
            signals.ids()
        );
    }
    let bump = signals(vec![modified(
        "Cargo.toml",
        "[dependencies]\nserde = \"1.0.1\"\n",
        "[dependencies]\nserde = \"1.0.2\"\n",
    )]);
    assert_eq!(bump.ids(), ["dependency-change"]);
}

#[test]
fn the_signal_adds_review_by_the_tests_reviewer_and_drops_no_step() {
    let mut with = SignalSet::default();
    let signal = |id| adlc_signals::Signal {
        id,
        from: adlc_signals::Source::Diff,
        reason: "Synthetic".into(),
    };
    with.merge([signal(SignalId::TestSetupChange)]);
    let alone = adlc_signals::steps::derive(&with, adlc_signals::steps::ORDER);
    assert!(alone.steps.iter().any(|step| step == "review"));
    assert_eq!(alone.reviewers, ["tests"]);
    assert_eq!(
        adlc_signals::steps::added_by(SignalId::TestSetupChange),
        ["review"]
    );
    assert!(!adlc_signals::steps::APPROVAL_RECORDED.contains(&SignalId::TestSetupChange));
    for other in SignalId::ALL {
        let mut before = SignalSet::default();
        before.merge([signal(other)]);
        let mut after = before.clone();
        after.merge([signal(SignalId::TestSetupChange)]);
        let before = adlc_signals::steps::derive(&before, adlc_signals::steps::ORDER);
        let after = adlc_signals::steps::derive(&after, adlc_signals::steps::ORDER);
        for step in &before.steps {
            // A run with steps has no `minimal` step.
            assert!(
                step == "minimal" || after.steps.contains(step),
                "{other:?}: {step}"
            );
        }
        for reviewer in &before.reviewers {
            assert!(after.reviewers.contains(reviewer), "{other:?}: {reviewer}");
        }
    }
}
