//! The Python pack on the synthetic `uv` workspace, with real pytest: what `test-first` takes
//! as proof (contract §6, "`test-first`: pytest outcomes") and how `build` proves the tests of
//! test-first from the JUnit results of pytest (contract §11.1, "Runner results at `build`").
#![cfg(unix)]
use super::{Scenario, evidence_repo, support};
use adlc_packs::{
    changes,
    steps::{self, Verdict},
};
use std::path::{Path, PathBuf};

/// The synthetic `uv` workspace of the Python pack.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/python/workspace")
}

/// Whether the test must skip because `python3 -m pytest` does not run.
fn skip_without_pytest(test: &str) -> bool {
    adlc_conformance::test_env::skip_without_program(
        test,
        "python3",
        &["-m", "pytest", "--version"],
        "Install Python 3 with pytest, for example with `bash scripts/python-tools.sh <folder>`, and put its bin folder first on PATH.",
    )
}

/// Copy the files of `from` below `to`, without caches.
fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if [
            ".mypy_cache",
            ".ruff_cache",
            ".pytest_cache",
            "__pycache__",
            ".venv",
        ]
        .iter()
        .any(|skip| name == *skip)
        {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            support::copy_fixture_text(&entry.path(), &target);
        }
    }
}

/// A run with `command` as its test command, in a repository that holds the Rust fixture and
/// the Python workspace. The run base holds both.
fn scenario(label: &str, command: &str) -> Scenario {
    let s = Scenario::new(label, true, command);
    copy_tree(&workspace(), &s.top);
    // The root ignore file of the Rust fixture is replaced by the one of the workspace.
    std::fs::write(s.top.join(".gitignore"), "/target\n__pycache__/\n.venv/\n").unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s
}

/// The new test file of each scenario: a member test, next to the member's `conftest.py`.
const TEST: &str = "packages/billing/tests/test_refund.py";

/// A test that imports the missing code in its own body, so it fails when it runs.
const FAILS_IN_ITS_BODY: &str = "import pytest\n\n\n@pytest.mark.parametrize(\"amount\", [100, 250])\ndef test_refund_returns_the_amount(amount: int) -> None:\n    from billing.refund import refund\n\n    assert refund(amount) == amount\n";

#[test]
fn test_first_takes_only_a_failed_pytest_test_of_the_run_as_proof() {
    if skip_without_pytest(
        "python_step::test_first_takes_only_a_failed_pytest_test_of_the_run_as_proof",
    ) {
        return;
    }
    for (label, test, expected) in [
        ("pytest-fails-in-body", FAILS_IN_ITS_BODY, None),
        (
            "pytest-import-error",
            "from billing.refund import refund\n\n\ndef test_refund() -> None:\n    assert refund(100) == 100\n",
            Some("collection, import or setup errors"),
        ),
        (
            "pytest-missing-fixture",
            "def test_refund(customer: str) -> None:\n    assert customer\n",
            Some("collection, import or setup errors"),
        ),
        (
            "pytest-skipped",
            "import pytest\n\n\n@pytest.mark.skip(reason=\"later\")\ndef test_refund() -> None:\n    assert False\n",
            Some("passed; it must fail first"),
        ),
        (
            "pytest-expected-failure",
            "import pytest\n\n\n@pytest.mark.xfail\ndef test_refund() -> None:\n    assert False\n",
            Some("passed; it must fail first"),
        ),
        (
            "pytest-strict-xpass",
            "import pytest\n\n\n@pytest.mark.xfail(strict=True)\ndef test_refund() -> None:\n    assert True\n",
            Some("expected failures passed"),
        ),
        (
            "pytest-no-test",
            "def check_refund() -> None:\n    assert False\n",
            Some("collected no test"),
        ),
    ] {
        let command = if label == "pytest-no-test" {
            format!("python3 -m pytest {TEST}")
        } else {
            "python3 -m pytest".to_string()
        };
        let s = scenario(label, &command);
        std::fs::write(s.top.join(TEST), test).unwrap();
        match (steps::test_first(&s.ctx()), expected) {
            (Verdict::Pass, None) => {}
            (Verdict::NotReady { message, .. }, Some(text)) => {
                assert!(message.contains(text), "{label}: {message}");
            }
            (verdict, _) => panic!("{label}: {verdict:?}"),
        }
    }
}

#[test]
fn build_proves_the_tests_of_test_first_from_the_junit_results_of_pytest() {
    if skip_without_pytest(
        "python_step::build_proves_the_tests_of_test_first_from_the_junit_results_of_pytest",
    ) {
        return;
    }
    let code = "def refund(amount: int) -> int:\n    return amount\n";
    // The configured command, through a prefix and with a path: the core asks pytest for
    // JUnit results, and each parametrized case of the test of test-first passed.
    for command in ["python3 -m pytest", "python3 -m pytest packages/billing -q"] {
        let s = scenario(&format!("pytest-build-{}", command.len()), command);
        std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{command}");
        std::fs::write(s.top.join("packages/billing/src/billing/refund.py"), code).unwrap();
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
        assert!(!s.state.join(steps::UNPROVEN_FILE).exists(), "{command}");
    }
    // A change that makes pytest leave the test of test-first out refuses, whatever the exit
    // code says.
    let s = scenario("pytest-build-ignored", "python3 -m pytest");
    std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("packages/billing/src/billing/refund.py"), code).unwrap();
    let conftest = std::fs::read_to_string(s.top.join("conftest.py")).unwrap();
    std::fs::write(
        s.top.join("conftest.py"),
        format!("{conftest}\n\ncollect_ignore_glob = [\"{TEST}\"]\n"),
    )
    .unwrap();
    let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
        panic!("a test of test-first that pytest did not run must refuse");
    };
    assert!(
        message.contains(&format!(
            "`{TEST}`: the runner results hold no entry for this file"
        )),
        "{message}"
    );
    // A skip that the change adds outside the test file refuses too.
    std::fs::write(
        s.top.join("conftest.py"),
        format!("{conftest}\n\ndef pytest_collection_modifyitems(items: list[pytest.Item]) -> None:\n    for item in items:\n        item.add_marker(pytest.mark.skip(reason=\"off\"))\n"),
    )
    .unwrap();
    let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
        panic!("a skipped test of test-first must refuse");
    };
    assert!(message.contains("was skipped or filtered out"), "{message}");
}

#[test]
fn build_records_a_pytest_command_form_that_the_core_does_not_know() {
    if skip_without_pytest(
        "python_step::build_records_a_pytest_command_form_that_the_core_does_not_know",
    ) {
        return;
    }
    // A wrapper script and a pytest command that sets its own JUnit file keep the exit code,
    // and the run records the test of test-first as unproven.
    for (label, command) in [
        ("pytest-wrapper", "./run-tests"),
        (
            "pytest-own-junit",
            "python3 -m pytest --junitxml=report.xml",
        ),
    ] {
        let s = Scenario::new(label, true, command);
        copy_tree(&workspace(), &s.top);
        std::fs::write(
            s.top.join(".gitignore"),
            "/target\n__pycache__/\n.venv/\n/report.xml\n",
        )
        .unwrap();
        evidence_repo::write_executable(
            &s.top.join("run-tests"),
            "#!/bin/sh\nexec python3 -m pytest \"$@\"\n",
            0o755,
        );
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{label}");
        std::fs::write(
            s.top.join("packages/billing/src/billing/refund.py"),
            "def refund(amount: int) -> int:\n    return amount\n",
        )
        .unwrap();
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{label}");
        let record = std::fs::read_to_string(s.state.join(steps::UNPROVEN_FILE)).unwrap();
        assert!(record.contains(TEST), "{label}: {record}");
    }
}
