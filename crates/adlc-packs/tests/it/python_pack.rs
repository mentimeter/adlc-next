//! The shipped Python pack: which files it owns, which it reads as tests or as test support,
//! and the focus and skip markers of pytest and unittest.
use adlc_packs::manifest::{Pack, builtin};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/python")
}

fn pack(id: &str) -> Pack {
    builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == id)
        .unwrap_or_else(|| panic!("built-in {id} pack"))
        .clone()
}

/// The files below `dir`, as paths from `dir` with `/`, without caches.
fn files(dir: &Path, prefix: &str, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name != ".gitignore" || name == "__pycache__" {
            continue;
        }
        let path = format!("{prefix}{name}");
        if entry.file_type().unwrap().is_dir() {
            files(&entry.path(), &format!("{path}/"), found);
        } else {
            found.push(path);
        }
    }
}

#[test]
fn the_pack_reads_the_files_of_the_synthetic_repositories_by_their_class() {
    let python = pack("python");
    let typescript = pack("typescript");
    // Each file of the three synthetic repositories, by the pack that owns it and its class.
    // A test is a file that `test-first` may write. Test support is code that only tests run,
    // such as `conftest.py`: `test-first` may not write it, and mutation does not mutate it. A
    // helper in a test folder stays code.
    let expected: &[(&str, Option<&str>, &str)] = &[
        ("workspace/.gitignore", None, "other"),
        ("workspace/pyproject.toml", None, "other"),
        ("workspace/conftest.py", Some("python"), "support"),
        ("workspace/tests/test_checkout.py", Some("python"), "test"),
        ("workspace/packages/billing/pyproject.toml", None, "other"),
        (
            "workspace/packages/billing/src/billing/__init__.py",
            Some("python"),
            "code",
        ),
        (
            "workspace/packages/billing/src/billing/invoice.py",
            Some("python"),
            "code",
        ),
        (
            "workspace/packages/billing/tests/conftest.py",
            Some("python"),
            "support",
        ),
        (
            "workspace/packages/billing/tests/test_invoice.py",
            Some("python"),
            "test",
        ),
        ("workspace/packages/shipping/pyproject.toml", None, "other"),
        (
            "workspace/packages/shipping/src/shipping/__init__.py",
            Some("python"),
            "code",
        ),
        (
            "workspace/packages/shipping/src/shipping/zones/__init__.py",
            Some("python"),
            "code",
        ),
        (
            "workspace/packages/shipping/src/shipping/zones/rates.py",
            Some("python"),
            "code",
        ),
        (
            "workspace/packages/shipping/tests/test_rates.py",
            Some("python"),
            "test",
        ),
        ("single/.gitignore", None, "other"),
        ("single/pyproject.toml", None, "other"),
        ("single/src/greet/__init__.py", Some("python"), "code"),
        ("single/src/greet/core.py", Some("python"), "code"),
        ("single/tests/test_core.py", Some("python"), "test"),
        ("mixed/.gitignore", None, "other"),
        ("mixed/pyproject.toml", None, "other"),
        ("mixed/package.json", None, "other"),
        ("mixed/tsconfig.json", None, "other"),
        ("mixed/api/notes/__init__.py", Some("python"), "code"),
        ("mixed/api/notes/store.py", Some("python"), "code"),
        ("mixed/api/tests/test_store.py", Some("python"), "test"),
        ("mixed/web/title.ts", Some("typescript"), "code"),
        ("mixed/web/title.test.ts", Some("typescript"), "test"),
    ];
    let mut found = Vec::new();
    files(&root(), "", &mut found);
    found.sort();
    let mut listed: Vec<String> = expected.iter().map(|(path, ..)| (*path).into()).collect();
    listed.sort();
    assert_eq!(
        found, listed,
        "the table names each file of the repositories"
    );
    // More paths that the repositories do not hold.
    let more: &[(&str, Option<&str>, &str)] = &[
        ("src/app/tests/helpers.py", Some("python"), "code"),
        ("tests/__init__.py", Some("python"), "code"),
        ("tests/fixtures/data.py", Some("python"), "code"),
        ("app/orders_test.py", Some("python"), "test"),
        ("app/test_orders.pyi", None, "other"),
        ("app/testing.py", Some("python"), "code"),
        ("app/contest.py", Some("python"), "code"),
    ];
    // The class of a file is the class of its path inside its repository.
    let inside = expected
        .iter()
        .map(|(path, owner, class)| (path.split_once('/').unwrap().1, owner, class));
    let more = more
        .iter()
        .map(|(path, owner, class)| (*path, owner, class));
    for (path, owner, class) in inside.chain(more) {
        for (pack, id) in [(&python, "python"), (&typescript, "typescript")] {
            let owns = *owner == Some(id);
            assert_eq!(pack.owns(path), owns, "{id} owns {path}");
            if owns {
                assert_eq!(pack.is_test(path), *class == "test", "{id} test {path}");
            }
        }
        assert_eq!(
            adlc_signals::test_support(path),
            *class == "support",
            "test support {path}"
        );
    }
    assert!(python.test.command.is_none() && python.test.results.is_none());
}

#[test]
fn focus_and_skip_markers_match_pytest_and_unittest_spellings() {
    let python = pack("python");
    for text in [
        "@pytest.mark.skip(reason=\"later\")",
        "@pytest.mark.skipif(sys.platform == \"win32\", reason=\"posix\")",
        "@pytest.mark.xfail",
        "@pytest.mark.xfail(strict=True)",
        "@mark.skip",
        "pytest.param(1, marks=pytest.mark.xfail)",
        "    pytest.skip(\"not yet\")",
        "    pytest.xfail(\"broken\")",
        "np = pytest.importorskip(\"numpy\")",
        "@unittest.skip(\"later\")",
        "@unittest.skipIf(True, \"off\")",
        "@unittest.skipUnless(False, \"off\")",
        "@unittest.expectedFailure",
        "        self.skipTest(\"off\")",
        "@pytest.mark.only",
        "@pytest.mark.focus",
    ] {
        assert!(python.has_test_focus_skip_marker(text), "{text}");
    }
    for text in [
        "assert total([1], 2) == 3",
        "@pytest.mark.parametrize(\"n\", [1, 2])",
        "@pytest.mark.skipped_later",
        "skipped = True",
        "def test_skip_logic() -> None:",
        "mark.skipping = 1",
        "@pytest.fixture",
    ] {
        assert!(!python.has_test_focus_skip_marker(text), "{text}");
    }
}

#[test]
fn a_member_scope_runs_only_for_changes_inside_the_member() {
    use adlc_packs::config::{At, select_test_command};
    use serde_json::json;
    // The workspace configures pytest at the root and a focused command for each member. The
    // core derives no scope for a uv workspace, so any change that a member scope does not
    // cover runs the whole configured command.
    let top = crate::support::scratch("python-member-scopes");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        json!({"test": {
            "command": "uv run --locked pytest",
            "scopes": [
                {"paths": ["packages/billing/**"], "command": "uv run --locked pytest packages/billing"},
                {"paths": ["packages/shipping/**"], "command": "uv run --locked pytest packages/shipping"},
            ],
        }})
        .to_string(),
    )
    .unwrap();
    for (files, expected) in [
        (
            vec!["packages/billing/src/billing/invoice.py"],
            vec!["uv run --locked pytest packages/billing"],
        ),
        (
            vec![
                "packages/billing/tests/test_invoice.py",
                "packages/billing/tests/conftest.py",
            ],
            vec!["uv run --locked pytest packages/billing"],
        ),
        (
            vec![
                "packages/billing/src/billing/invoice.py",
                "packages/shipping/src/shipping/zones/rates.py",
            ],
            vec![
                "uv run --locked pytest packages/billing",
                "uv run --locked pytest packages/shipping",
            ],
        ),
        // The root test setup, a root test and the lock file can change every member's tests.
        (vec!["conftest.py"], vec!["uv run --locked pytest"]),
        (
            vec!["tests/test_checkout.py"],
            vec!["uv run --locked pytest"],
        ),
        (
            vec!["packages/billing/src/billing/invoice.py", "uv.lock"],
            vec!["uv run --locked pytest"],
        ),
        (vec!["pyproject.toml"], vec!["uv run --locked pytest"]),
    ] {
        let changed: Vec<String> = files.iter().map(|file| (*file).to_string()).collect();
        let selected = select_test_command(&top, At::Worktree, &changed)
            .unwrap()
            .unwrap();
        let commands: Vec<&str> = std::iter::once(selected.command.as_str())
            .chain(selected.more.iter().map(|scope| scope.command.as_str()))
            .collect();
        assert_eq!(commands, expected, "{files:?}");
    }
}
