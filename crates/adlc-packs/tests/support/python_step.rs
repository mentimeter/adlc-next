//! The Python pack on the synthetic `uv` workspace, with real pytest: what `test-first` takes
//! as proof (contract §6, "`test-first`: pytest outcomes") and how `build` proves the tests of
//! test-first from the JUnit results of pytest (contract §11.1, "Runner results at `build`").
#![cfg(unix)]
use super::{Scenario, evidence_repo, support};
use crate::template;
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

/// Whether `python3 -m pytest` actually runs. `skip_without_pytest` only checks that
/// `python3` starts; a Python without pytest is also a machine without pytest.
fn skip_without_pytest_module(test: &str) -> bool {
    let runs = std::process::Command::new("python3")
        .args(["-m", "pytest", "--version"])
        .output()
        .is_ok_and(|output| output.status.success());
    if runs {
        return false;
    }
    adlc_conformance::test_env::skip(
        test,
        "Python 3 with pytest",
        "Install Python 3 with pytest, for example with `bash scripts/python-tools.sh <folder>`, and put its bin folder first on PATH.",
    );
    true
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

/// The mypy cache of the workspace, built once by this test binary: mypy runs on a copy of the
/// workspace, and the template holds the copy with its `.mypy_cache`. The name holds the
/// digest of the workspace and the version of mypy, because a change to either gives another
/// cache. `None` when mypy does not run.
fn mypy_cache_template() -> Option<template::Template> {
    let version = std::process::Command::new("mypy")
        .arg("--version")
        .output()
        .ok()?;
    let version: String = String::from_utf8_lossy(&version.stdout)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let name = format!(
        "python-mypy-cache-{:016x}-{version}",
        template::digest(&workspace())
    );
    Some(template::prepared(&name, |tree| {
        copy_tree(&workspace(), tree);
        let out = std::process::Command::new("mypy")
            .current_dir(tree)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mypy on the workspace: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(tree.join(".mypy_cache").is_dir());
        String::new()
    }))
}

/// Copies the mypy cache of the workspace into `top`, so that mypy checks again only the files
/// that a row adds or changes. mypy checks each cached file against its source, its version
/// and its options, so the cache does not change a result. Without a mypy that runs, it
/// copies nothing.
fn warm_mypy_cache(top: &Path) {
    if let Some(cache) = mypy_cache_template() {
        let target = top.join(".mypy_cache");
        std::fs::create_dir(&target).unwrap();
        template::copy(&cache.path.join(".mypy_cache"), &target);
    }
}

/// A run with `command` as its test command, in a repository that holds the Rust fixture and
/// the Python workspace. The run base holds both.
fn plain_scenario(label: &str, command: &str) -> Scenario {
    let s = Scenario::new(label, true, command);
    copy_tree(&workspace(), &s.top);
    // The root ignore file of the Rust fixture is replaced by the one of the workspace.
    std::fs::write(s.top.join(".gitignore"), "/target\n__pycache__/\n.venv/\n").unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s
}

/// [`plain_scenario`] with the mypy cache of the workspace, for a row that runs real mypy.
fn scenario(label: &str, command: &str) -> Scenario {
    let s = plain_scenario(label, command);
    warm_mypy_cache(&s.top);
    s
}

/// The new test file of each scenario: a member test, next to the member's `conftest.py`.
const TEST: &str = "packages/billing/tests/test_refund.py";

/// A test that imports the missing code in its own body, so it fails when it runs.
const FAILS_IN_ITS_BODY: &str = "import pytest\n\n\n@pytest.mark.parametrize(\"amount\", [100, 250])\ndef test_refund_returns_the_amount(amount: int) -> None:\n    from billing.refund import refund\n\n    assert refund(amount) == amount\n";

/// A stand-in for `python3 -m pytest` that prints the recorded outcomes of the pytest cases of
/// the Python pack: it reads the changed test file to pick the summary that pytest prints.
const FAKE_PYTHON3_PYTEST: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "Python 3.12.0"
  exit 0
fi
case " $* " in *" -I "*) exit 0 ;; esac
file="packages/billing/tests/test_refund.py"
if [ ! -f "$file" ]; then exit 5; fi
text=$(cat "$file")
case "$text" in
  *"def check_refund"*) echo "collected 0 items"; exit 5 ;;
esac
if printf '%s' "$text" | grep -q 'pytest.mark.skip('; then exit 0; fi
if printf '%s' "$text" | grep -q 'xfail(strict=True)'; then
  echo "FAILED $file::test_refund - [XPASS(strict)]"
  exit 1
fi
if printf '%s' "$text" | grep -q 'pytest.mark.xfail'; then exit 0; fi
if printf '%s' "$text" | grep -q '^from billing.refund import refund'; then
  echo "ERROR $file - ImportError: cannot import name 'refund'"
  exit 2
fi
if printf '%s' "$text" | grep -q 'def test_refund(customer: str)'; then
  echo "ERROR $file::test_refund - fixture 'customer' not found"
  exit 1
fi
echo "FAILED $file::test_refund_returns_the_amount[100] - AssertionError: assert 0 == 100"
echo "FAILED $file::test_refund_returns_the_amount[250] - AssertionError: assert 0 == 250"
exit 1
"#;

#[test]
fn test_first_takes_only_a_failed_pytest_test_of_the_run_as_proof() {
    if support::with_fake_tools(
        "steps::python_step::test_first_takes_only_a_failed_pytest_test_of_the_run_as_proof",
        &[("python3", FAKE_PYTHON3_PYTEST)],
    )
    .is_none()
    {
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
        let s = plain_scenario(label, &command);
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

/// A stand-in for `python3 -m pytest` that fails while the missing code is absent and writes
/// the recorded JUnit XML that pytest writes when it runs at `build`.
const FAKE_PYTHON3_JUNIT: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "Python 3.12.0"
  exit 0
fi
case " $* " in *" -I "*) exit 0 ;; esac
junit=""
for arg in "$@"; do
  case "$arg" in --junitxml=*) junit="${arg#--junitxml=}" ;; esac
done
file="packages/billing/tests/test_refund.py"
if [ ! -f packages/billing/src/billing/refund.py ]; then
  echo "FAILED $file::test_refund_returns_the_amount[100] - AssertionError: assert 0 == 100"
  exit 1
fi
if [ -z "$junit" ]; then exit 0; fi
mode=$(cat .git/fake-pytest-mode 2>/dev/null || echo pass)
case "$mode" in
  ignored)
    cat > "$junit" <<EOF
<testsuites><testsuite name="pytest"><testcase classname="tests.test_checkout" name="test_checkout" file="tests/test_checkout.py"/></testsuite></testsuites>
EOF
    ;;
  skipped)
    cat > "$junit" <<EOF
<testsuites><testsuite name="pytest"><testcase classname="packages.billing.tests.test_refund" name="test_refund" file="$file"><skipped/></testcase></testsuite></testsuites>
EOF
    ;;
  *)
    cat > "$junit" <<EOF
<testsuites><testsuite name="pytest"><testcase classname="packages.billing.tests.test_refund" name="test_refund_returns_the_amount[100]" file="$file"/><testcase classname="packages.billing.tests.test_refund" name="test_refund_returns_the_amount[250]" file="$file"/></testsuite></testsuites>
EOF
    ;;
esac
exit 0
"#;

#[test]
fn build_proves_the_tests_of_test_first_from_the_junit_results_of_pytest() {
    if support::with_fake_tools(
        "steps::python_step::build_proves_the_tests_of_test_first_from_the_junit_results_of_pytest",
        &[("python3", FAKE_PYTHON3_JUNIT)],
    )
    .is_none()
    {
        return;
    }
    let code = "def refund(amount: int) -> int:\n    return amount\n";
    // The configured command, through a prefix and with a path: the core asks pytest for
    // JUnit results, and each parametrized case of the test of test-first passed.
    for command in ["python3 -m pytest", "python3 -m pytest packages/billing -q"] {
        let s = plain_scenario(&format!("pytest-build-{}", command.len()), command);
        std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{command}");
        std::fs::write(s.top.join("packages/billing/src/billing/refund.py"), code).unwrap();
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
        assert!(!s.state.join(steps::UNPROVEN_FILE).exists(), "{command}");
    }
    // A change that makes pytest leave the test of test-first out refuses, whatever the exit
    // code says.
    let s = plain_scenario("pytest-build-ignored", "python3 -m pytest");
    std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("packages/billing/src/billing/refund.py"), code).unwrap();
    let conftest = std::fs::read_to_string(s.top.join("conftest.py")).unwrap();
    std::fs::write(
        s.top.join("conftest.py"),
        format!("{conftest}\n\ncollect_ignore_glob = [\"{TEST}\"]\n"),
    )
    .unwrap();
    std::fs::write(s.top.join(".git/fake-pytest-mode"), "ignored").unwrap();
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
    std::fs::write(s.top.join(".git/fake-pytest-mode"), "skipped").unwrap();
    let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
        panic!("a skipped test of test-first must refuse");
    };
    assert!(message.contains("was skipped or filtered out"), "{message}");
}

/// A stand-in for `python3 -m pytest` that fails until the code exists and then passes. It
/// writes no results file, because the core did not ask for one.
const FAKE_PYTHON3_PLAIN: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "Python 3.12.0"
  exit 0
fi
case " $* " in *" -I "*) exit 0 ;; esac
if [ -f packages/billing/src/billing/refund.py ]; then
  echo "1 passed"
  exit 0
fi
echo "FAILED packages/billing/tests/test_refund.py::test_refund_returns_the_amount[100] - AssertionError"
exit 1
"#;

#[test]
fn build_records_a_pytest_command_form_that_the_core_does_not_know() {
    if support::with_fake_tools(
        "steps::python_step::build_records_a_pytest_command_form_that_the_core_does_not_know",
        &[("python3", FAKE_PYTHON3_PLAIN)],
    )
    .is_none()
    {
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

/// The run base of a static check row: the workspace as it is, or without its Ruff and mypy
/// tables.
#[derive(Clone, Copy, PartialEq)]
enum Base {
    Configured,
    Unconfigured,
}

/// The workspace `pyproject.toml` without its `[tool.ruff…]` and `[tool.mypy]` tables.
fn without_tool_tables(text: &str) -> String {
    let mut kept = String::new();
    let mut skip = false;
    for line in text.lines() {
        if line.starts_with('[') {
            skip = line.starts_with("[tool.ruff") || line.starts_with("[tool.mypy");
        }
        if !skip {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

/// A source file of the billing member that Ruff and mypy accept.
const CLEAN: &str = "def refund(amount: int) -> int:\n    return amount\n";

#[derive(Clone, Copy)]
enum Step {
    TestFirst,
    StaticChecks,
}

#[derive(Clone, Copy)]
struct Row {
    label: &'static str,
    step: Step,
    base: Base,
    /// Whether the run config declares the Ruff format and lint repository checks.
    ruff: bool,
    override_: Option<(&'static str, &'static str)>,
    change: &'static [(&'static str, &'static str)],
    runs: &'static [&'static str],
    refused: Option<&'static str>,
}

/// Recorded outputs for the Python tools of the static-check table. One row per tool runs
/// the real program; the other rows read what these print.
const FAKE_MYPY: &str = "#!/bin/sh\nif [ -f .git/fake-mypy-fail ]; then\n  file=$(cat .git/fake-mypy-target)\n  printf '%s:1:1: error: Incompatible type  [misc]\n' \"$file\"\n  exit 1\nfi\nexit 0\n";
const FAKE_RUFF_FORMAT: &str = "#!/bin/sh\nfile=$(cat .git/fake-ruff-target)\nif [ -f .git/fake-ruff-format-fail ]; then\n  printf 'Would reformat: %s\n' \"$file\"\n  exit 1\nfi\nexit 0\n";
const FAKE_RUFF_CHECK: &str = "#!/bin/sh\nfile=$(cat .git/fake-ruff-target)\nif [ -f .git/fake-ruff-check-fail ]; then\n  printf '%s:1:1: F401 os imported but unused\n' \"$file\"\n  exit 1\nfi\nexit 0\n";

/// The test command of the simulated red run of a row that does not use real pytest.
const FAKE_RED: &str = "git diff --no-index --quiet -- .git/green .git/green";

#[test]
fn python_static_checks_run_only_when_the_run_base_configures_their_tool() {
    let test =
        "steps::python_step::python_static_checks_run_only_when_the_run_base_configures_their_tool";
    const SOURCE: &str = "packages/billing/src/billing/refund.py";
    const MYPY_TEXT: &str = "def test_refund() -> None:\n    total: int = \"100\"\n    assert total\n    assert False\n";
    const RUFF_LINT: &str = "import os\n\n\ndef test_refund() -> None:\n    from billing.refund import refund\n\n    assert refund(100) == 100\n";
    const RUFF_FORMAT: &str =
        "def test_refund() -> None:\n    assert refund_amount( 100 ) == 100\n";
    const MISSING_NAMES: &str = "def test_refund() -> None:\n    from billing.invoice import refund, total\n\n    assert refund(total([100], 0, 1)) == 100\n";
    let rows: [Row; 12] = [
        Row {
            label: "py-static-clean",
            step: Step::StaticChecks,
            base: Base::Configured,
            ruff: false,
            override_: None,
            change: &[(SOURCE, CLEAN)],
            runs: &["python-mypy"],
            refused: None,
        },
        Row {
            label: "py-static-type",
            step: Step::StaticChecks,
            base: Base::Configured,
            ruff: false,
            override_: None,
            change: &[(
                SOURCE,
                "def refund(amount: int) -> int:\n    return str(amount)\n",
            )],
            runs: &["python-mypy"],
            refused: Some("python/mypy"),
        },
        Row {
            label: "py-static-unconfigured",
            step: Step::StaticChecks,
            base: Base::Unconfigured,
            ruff: false,
            override_: None,
            change: &[(
                SOURCE,
                "def refund(amount: int) -> int:\n    return str(amount)\n",
            )],
            runs: &[],
            refused: None,
        },
        Row {
            label: "py-static-config-in-change",
            step: Step::StaticChecks,
            base: Base::Unconfigured,
            ruff: false,
            override_: None,
            change: &[
                (
                    SOURCE,
                    "def refund(amount: int) -> int:\n    return str(amount)\n",
                ),
                ("mypy.ini", "[mypy]\nfiles = src\n"),
            ],
            runs: &[],
            refused: None,
        },
        Row {
            label: "py-static-override",
            step: Step::StaticChecks,
            base: Base::Unconfigured,
            ruff: false,
            override_: Some((
                "python/mypy",
                "python3 -c \"raise SystemExit('override ran')\"",
            )),
            change: &[(SOURCE, CLEAN)],
            runs: &["python-mypy"],
            refused: Some("python/mypy"),
        },
        Row {
            label: "py-test-first-clean",
            step: Step::TestFirst,
            base: Base::Configured,
            ruff: true,
            override_: None,
            change: &[(TEST, FAILS_IN_ITS_BODY)],
            runs: &[
                "repository-ruff-format",
                "python-mypy",
                "repository-ruff-check",
            ],
            refused: None,
        },
        Row {
            label: "py-test-first-ruff-lint",
            step: Step::TestFirst,
            base: Base::Configured,
            ruff: true,
            override_: None,
            change: &[(TEST, RUFF_LINT)],
            runs: &[
                "repository-ruff-format",
                "python-mypy",
                "repository-ruff-check",
            ],
            refused: Some("repository/ruff-check"),
        },
        Row {
            label: "py-test-first-ruff-format",
            step: Step::TestFirst,
            base: Base::Configured,
            ruff: true,
            override_: None,
            change: &[(TEST, RUFF_FORMAT)],
            runs: &["repository-ruff-format"],
            refused: Some("repository/ruff-format"),
        },
        Row {
            label: "py-test-first-mypy",
            step: Step::TestFirst,
            base: Base::Configured,
            ruff: true,
            override_: None,
            change: &[(TEST, MYPY_TEXT)],
            runs: &["repository-ruff-format", "python-mypy"],
            refused: Some("python/mypy"),
        },
        Row {
            label: "py-test-first-missing-names",
            step: Step::TestFirst,
            base: Base::Configured,
            ruff: true,
            override_: None,
            change: &[(TEST, MISSING_NAMES)],
            runs: &[
                "repository-ruff-format",
                "python-mypy",
                "repository-ruff-check",
            ],
            refused: None,
        },
        Row {
            label: "py-test-first-unconfigured",
            step: Step::TestFirst,
            base: Base::Unconfigured,
            ruff: false,
            override_: None,
            change: &[(TEST, MYPY_TEXT)],
            runs: &[],
            refused: None,
        },
        Row {
            label: "py-test-first-config-in-change",
            step: Step::TestFirst,
            base: Base::Unconfigured,
            ruff: false,
            override_: None,
            change: &[
                (TEST, MYPY_TEXT),
                ("mypy.ini", "[mypy]\nfiles = packages\n"),
            ],
            runs: &[],
            refused: None,
        },
    ];
    for Row {
        label,
        step,
        base,
        ruff,
        override_,
        change,
        runs,
        refused,
    } in rows
    {
        // Keep one real row for each Python tool; the other rows use recorded output.
        let real = match label {
            "py-static-type" => Some("mypy"),
            "py-test-first-clean" => Some("pytest"),
            "py-test-first-ruff-lint" => Some("ruff"),
            _ => None,
        };
        if real == Some("mypy")
            && adlc_conformance::test_env::skip_without_program(
                test,
                "mypy",
                &["--version"],
                "Install mypy, for example with `bash scripts/python-tools.sh <folder>`, and put its bin folder first on PATH.",
            )
        {
            continue;
        }
        if real == Some("pytest") && skip_without_pytest_module(test) {
            continue;
        }
        if real == Some("ruff")
            && adlc_conformance::test_env::skip_without_program(
                test,
                "ruff",
                &["--version"],
                "Install Ruff, for example with `bash scripts/python-tools.sh <folder>`, and put its bin folder first on PATH.",
            )
        {
            continue;
        }
        let command = if matches!(step, Step::TestFirst) && real != Some("pytest") {
            FAKE_RED
        } else {
            "python3 -m pytest"
        };
        let s = Scenario::new(label, true, command);
        copy_tree(&workspace(), &s.top);
        std::fs::write(s.top.join(".gitignore"), "/target\n__pycache__/\n.venv/\n").unwrap();
        if base == Base::Unconfigured {
            let path = s.top.join("pyproject.toml");
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, without_tool_tables(&text)).unwrap();
        }
        evidence_repo::write_executable(&s.top.join(".git/fake-mypy"), FAKE_MYPY, 0o755);
        evidence_repo::write_executable(
            &s.top.join(".git/fake-ruff-format"),
            FAKE_RUFF_FORMAT,
            0o755,
        );
        evidence_repo::write_executable(
            &s.top.join(".git/fake-ruff-check"),
            FAKE_RUFF_CHECK,
            0o755,
        );
        let target = change[0].0;
        std::fs::write(s.top.join(".git/fake-mypy-target"), target).unwrap();
        std::fs::write(s.top.join(".git/fake-ruff-target"), target).unwrap();
        let fake_mypy_fail = label == "py-test-first-mypy";
        let fake_ruff_format_fail = label == "py-test-first-ruff-format";
        let fake_ruff_check_fail = false;
        if fake_mypy_fail {
            std::fs::write(s.top.join(".git/fake-mypy-fail"), "").unwrap();
        }
        if fake_ruff_format_fail {
            std::fs::write(s.top.join(".git/fake-ruff-format-fail"), "").unwrap();
        }
        if fake_ruff_check_fail {
            std::fs::write(s.top.join(".git/fake-ruff-check-fail"), "").unwrap();
        }
        let mut config = serde_json::json!({"test": {"command": command}});
        if let Some((key, command)) = override_ {
            config["staticChecks"] = serde_json::json!({key: command});
        } else if base == Base::Configured && runs.contains(&"python-mypy") && real != Some("mypy")
        {
            config["staticChecks"] = serde_json::json!({"python/mypy": "./.git/fake-mypy"});
        }
        if ruff {
            let (format, check) = if real == Some("ruff") {
                ("ruff format --check {files}", "ruff check {files}")
            } else {
                ("./.git/fake-ruff-format", "./.git/fake-ruff-check")
            };
            config["repositoryChecks"] = serde_json::json!([
                {
                    "name": "ruff-format",
                    "kind": "format",
                    "command": format,
                    "paths": ["**/*.py"],
                },
                {
                    "name": "ruff-check",
                    "kind": "lint",
                    "command": check,
                    "paths": ["**/*.py"],
                },
            ]);
        }
        std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
        support::commit_config(&s.top);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        if real == Some("mypy") {
            warm_mypy_cache(&s.top);
        }
        for (path, text) in change {
            std::fs::write(s.top.join(path), text).unwrap();
        }
        let (verdict, trace) = match step {
            Step::TestFirst => adlc_packs::trace::recording(|| steps::test_first(&s.ctx())),
            Step::StaticChecks => {
                assert_eq!(steps::record_minimal(&s.ctx()), Verdict::Pass, "{label}");
                let instruction = steps::static_check_instruction(&s.top, &s.state)
                    .unwrap()
                    .unwrap_or_default();
                // A check that does not run says so, with the files that turn it on.
                let silent = "python/mypy does not run (the run base has no ";
                assert_eq!(
                    instruction.contains(silent),
                    base == Base::Unconfigured && override_.is_none(),
                    "{label}: {instruction}"
                );
                let mut ctx = s.ctx();
                ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
                adlc_packs::trace::recording(|| steps::static_checks(&ctx))
            }
        };
        let ran: Vec<String> = trace
            .commands
            .iter()
            .filter_map(|command| command["id"].as_str())
            // A failed check runs again on the run base as `<id>-base`.
            .filter(|id| {
                (id.starts_with("python-") || id.starts_with("repository-"))
                    && !id.ends_with("-base")
            })
            .map(str::to_owned)
            .collect();
        assert_eq!(ran, runs, "{label}: {:?}", trace.commands);
        match (refused, verdict) {
            (None, Verdict::Pass) => {}
            (Some(check), Verdict::NotReady { message, .. }) => {
                assert!(
                    message.contains(&format!("Static check `{check}`")),
                    "{label}: {message}"
                );
            }
            (expected, verdict) => panic!("{label}: expected {expected:?}, got {verdict:?}"),
        }
        // The checks change no file of the change.
        for (path, text) in change {
            assert_eq!(
                &std::fs::read_to_string(s.top.join(path)).unwrap(),
                text,
                "{label}"
            );
        }
    }
}

#[test]
fn mutation_runs_the_member_tests_and_stops_at_the_first_failed_test() {
    if skip_without_pytest(
        "python_step::mutation_runs_the_member_tests_and_stops_at_the_first_failed_test",
    ) {
        return;
    }
    let s = scenario("pytest-related-mutation", "python3 -m pytest");
    let result = adlc_packs::mutation::mutate_reply(&serde_json::json!({
        "repo": s.top,
        "pack": "python",
        "testCommand": "python3 -m pytest",
        "changed": [{"file": "packages/billing/src/billing/invoice.py", "lines": null}],
    }));
    // The root package lists billing, so its tests stay. Shipping does not, so its tests are
    // left out.
    let related = "python3 -m pytest -v --color=no --override-ini=console_output_style=classic -p no:cacheprovider --ignore=packages/shipping";
    let mutants = result["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{result}"));
    let ran: Vec<_> = mutants
        .iter()
        .filter(|m| m["outcome"] == "killed" || m["outcome"] == "survived")
        .collect();
    assert!(!ran.is_empty(), "{result}");
    for m in &ran {
        assert_eq!(m["command"], related, "{result}");
        assert_eq!(m["tests"], "related", "{result}");
    }
    // A killed mutant stops at the failed line of a billing test that passed in the baseline.
    let stopped: Vec<&str> = ran.iter().filter_map(|m| m["stoppedAt"].as_str()).collect();
    assert!(!stopped.is_empty(), "{result}");
    for line in &stopped {
        assert!(
            line.starts_with("packages/billing/tests/test_invoice.py::")
                || line.starts_with("tests/test_checkout.py::"),
            "{line}"
        );
        assert!(line.ends_with(" FAILED"), "{line}");
    }
    assert!(
        ran.iter()
            .filter(|m| m["outcome"] == "survived")
            .all(|m| m.get("stoppedAt").is_none()),
        "{result}"
    );
}

/// A stand-in for `python3 -m pytest` that is red until `.git/refund-ready` exists at build,
/// and then writes the recorded JUnit results for the narrowed command.
const FAKE_PYTHON3_RELATED: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "Python 3.12.0"
  exit 0
fi
case " $* " in *" -I "*) exit 0 ;; esac
file="packages/billing/tests/test_refund.py"
junit=""
for arg in "$@"; do
  case "$arg" in --junitxml=*) junit="${arg#--junitxml=}" ;; esac
done
if [ ! -f .git/refund-ready ]; then
  echo "FAILED $file::test_refund_is_ready - AssertionError: assert False"
  exit 1
fi
if [ -z "$junit" ]; then
  echo "1 passed"
  exit 0
fi
cat > "$junit" <<EOF
<testsuites><testsuite name="pytest"><testcase classname="packages.billing.tests.test_refund" name="test_refund_is_ready" file="$file"/></testsuite></testsuites>
EOF
exit 0
"#;

#[test]
fn related_build_narrows_a_pytest_command_to_the_changed_tests() {
    if support::with_fake_tools(
        "steps::python_step::related_build_narrows_a_pytest_command_to_the_changed_tests",
        &[("python3", FAKE_PYTHON3_RELATED)],
    )
    .is_none()
    {
        return;
    }
    // The test fails until a file outside the change exists, so the change holds only the test.
    let test = "from pathlib import Path\n\n\ndef test_refund_is_ready() -> None:\n    assert Path(\".git/refund-ready\").exists()\n";
    #[derive(Clone, Copy, Debug)]
    enum Source {
        None,
        Billing,
        Both,
    }
    // Each row: the test command, the source change beside the test, and the command that
    // build selects with its reason, or `None` when an agent picks the tests.
    type Row<'a> = (&'a str, Source, Option<(&'a str, &'a str)>);
    let rows: [Row; 6] = [
        (
            "python3 -m pytest",
            Source::None,
            Some((
                "python3 -m pytest ./packages/billing/tests/test_refund.py",
                "changed tests only",
            )),
        ),
        (
            "python3 -m pytest -q --strict-markers",
            Source::None,
            Some((
                "python3 -m pytest -q --strict-markers ./packages/billing/tests/test_refund.py",
                "changed tests only",
            )),
        ),
        // A source change leaves out the member that it cannot reach (contract §11.1,
        // "Left-out packages").
        (
            "python3 -m pytest",
            Source::Billing,
            Some((
                "python3 -m pytest --ignore=packages/shipping",
                "changed files and the workspace packages that can reach them",
            )),
        ),
        // When every member can reach a changed file, the whole configured command runs.
        (
            "python3 -m pytest",
            Source::Both,
            Some((
                "python3 -m pytest",
                "every workspace package can reach a changed file, so the whole command runs",
            )),
        ),
        // A path or an option that the pack does not list gives no narrowed form, so an
        // agent picks the tests.
        ("python3 -m pytest packages", Source::None, None),
        ("python3 -m pytest --maxfail=2", Source::None, None),
    ];
    for (command, source, expected) in rows {
        let label = format!("pytest-related-{}-{source:?}", command.len());
        let s = Scenario::new(&label, true, command);
        copy_tree(&workspace(), &s.top);
        std::fs::write(s.top.join(".gitignore"), "/target\n__pycache__/\n.venv/\n").unwrap();
        std::fs::write(
            s.top.join(".adlc/config.json"),
            serde_json::json!({"test": {"command": command, "selection": "related"}}).to_string(),
        )
        .unwrap();
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        std::fs::write(s.top.join(TEST), test).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{label}");
        support::commit(&s.top);
        let mut ctx = s.ctx();
        let frozen_at = support::git(&s.top, &["rev-parse", "HEAD"]);
        ctx.frozen_at = Some(frozen_at);
        std::fs::write(s.top.join(".git/refund-ready"), "").unwrap();
        if matches!(source, Source::Billing | Source::Both) {
            std::fs::write(
                s.top.join("packages/billing/src/billing/refund.py"),
                "def refund(amount: int) -> int:\n    return amount\n",
            )
            .unwrap();
        }
        if matches!(source, Source::Both) {
            let rates = s.top.join("packages/shipping/src/shipping/zones/rates.py");
            let text = std::fs::read_to_string(&rates).unwrap();
            std::fs::write(
                &rates,
                format!("{text}\n\ndef free_shipping() -> bool:\n    return True\n"),
            )
            .unwrap();
        }
        if !matches!(source, Source::None) {
            support::commit(&s.top);
        }
        let verdict = steps::build(&ctx);
        let Some((narrowed, reason)) = expected else {
            assert!(
                matches!(&verdict, Verdict::Refused { code, .. } if *code == "related-tests-needed"),
                "{label}: {verdict:?}"
            );
            continue;
        };
        assert_eq!(verdict, Verdict::Pass, "{label}");
        // pytest wrote JUnit results for the selected command, so the tests of test-first are
        // proven, also for the left-out command and the whole fallback.
        assert!(
            !s.state.join(steps::UNPROVEN_FILE).exists(),
            "{label}: the tests of test-first stayed unproven"
        );
        let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
        let record = steps::statement_related_tests(&s.state, "build", &tree)
            .unwrap()
            .unwrap_or_else(|| panic!("{label}: no related record"));
        assert_eq!(record["source"], "deterministic", "{label}");
        assert_eq!(record["commands"][0]["command"], narrowed, "{record}");
        assert_eq!(record["commands"][0]["reason"], reason, "{record}");
        // Only a narrowed command of the changed tests proves its tests by its form.
        assert_eq!(
            record["commands"][0]["verified"],
            matches!(source, Source::None),
            "{record}"
        );
    }
}
