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
    // Each file of the four synthetic repositories, by the pack that owns it and its class.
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
        ("test-repo/.gitignore", None, "other"),
        ("test-repo/pyproject.toml", None, "other"),
        ("test-repo/src/shipping/__init__.py", Some("python"), "code"),
        ("test-repo/src/shipping/fees.py", Some("python"), "code"),
        ("test-repo/src/shipping/zones.py", Some("python"), "code"),
        ("test-repo/tests/test_failing.py", Some("python"), "test"),
        ("test-repo/tests/test_hollow.py", Some("python"), "test"),
        ("test-repo/tests/test_passing.py", Some("python"), "test"),
        ("test-repo/tests/test_strong.py", Some("python"), "test"),
        ("test-repo/tests/test_zones.py", Some("python"), "test"),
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

#[test]
fn the_syntax_check_compiles_each_file_without_bytecode_or_project_code() {
    if adlc_conformance::test_env::skip_without_program(
        "python_pack::the_syntax_check_compiles_each_file_without_bytecode_or_project_code",
        "python3",
        &["--version"],
        "Install Python 3 and put it first on PATH.",
    ) {
        return;
    }
    let scratch = adlc_conformance::target_scratch!("python-syntax-check");
    for (name, text) in [
        (
            "good.py",
            "def good(a: int) -> int:\n    return 1 if a > 1 else 2\n",
        ),
        // Compiling runs no code: the import and the call would fail if they ran.
        ("other.py", "import no_such_module\n\nraise SystemExit(3)\n"),
        ("bad.py", "def bad(a):\n    return a >\n"),
        ("outside.py", "return 1\n"),
        // A local module named like the standard library is not imported.
        ("ast.py", "raise SystemExit(4)\n"),
    ] {
        std::fs::write(scratch.path.join(name), text).unwrap();
    }
    let command = pack("python")
        .syntax_check
        .expect("the pack names a syntax check");
    for (files, passes) in [
        (vec!["good.py"], true),
        (vec!["good.py", "other.py"], true),
        (vec!["bad.py"], false),
        (vec!["outside.py"], false),
        (vec!["good.py", "bad.py"], false),
        (vec!["bad.py", "good.py"], false),
    ] {
        let mut words = adlc_packs::command::words(&command);
        let at = words.iter().position(|word| word == "{files}").unwrap();
        words.splice(at..=at, files.iter().map(|file| file.to_string()));
        assert_eq!(words[0], "python3", "the syntax check runs python3");
        let output = std::process::Command::new("python3")
            .args(&words[1..])
            .current_dir(&scratch.path)
            .env_remove("PYTHONDONTWRITEBYTECODE")
            .output()
            .unwrap();
        assert_eq!(output.status.success(), passes, "{files:?}: {output:?}");
        if !passes {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.starts_with("SyntaxError "), "{files:?}: {stderr}");
        }
    }
    assert!(
        !scratch.path.join("__pycache__").exists(),
        "the check wrote bytecode"
    );
}

#[test]
fn mutation_rules_cover_python_forms_and_skip_what_they_must() {
    let mut engine = adlc_packs::mutation::builtin("python").unwrap();
    let wrap = |body: &str| {
        let body: String = body.lines().map(|line| format!("    {line}\n")).collect();
        format!("def probe(a, b, c, d, ready, items):\n{body}")
    };
    for (body, expect, none_of) in [
        (
            "return a < b and c != d\n",
            &[
                "lt-to-lte",
                "lt-to-gt",
                "lt-to-gte",
                "ne-to-eq",
                "and-to-or",
                "return-none",
            ][..],
            &["negate-condition"][..],
        ),
        ("return a or b\n", &["or-to-and"], &["and-to-or"]),
        ("return a is None\n", &["is-to-is-not"], &[]),
        (
            "x = a + b * c // d\n",
            &[
                "add-to-subtract",
                "multiply-to-add",
                "floor-divide-to-multiply",
            ],
            &[],
        ),
        ("a += 1\n", &["add-assign-to-subtract"], &[]),
        // Only decimal integers move. Floats, hexadecimal and underscores stay.
        ("x = 12\n", &["integer-plus-one", "integer-minus-one"], &[]),
        (
            "x = 1.5 + 0xff + 1_000\n",
            &["add-to-subtract"],
            &["integer-plus-one", "integer-minus-one"],
        ),
        ("x = not ready\n", &["remove-not"], &[]),
        (
            "x = True\ny = False\n",
            &["true-to-false", "false-to-true"],
            &[],
        ),
        (
            "if ready:\n    pass\nelif a:\n    pass\nwhile b:\n    break\nx = 1 if c else 2\n",
            &["negate-condition"],
            &[],
        ),
        (
            "if ready:\n    return\nreturn a\n",
            &["remove-early-return", "return-none"],
            &[],
        ),
        // Text that only looks like code is no target.
        (
            "x = \"a < b and 12 True\"\n# a < b and 12\n",
            &[],
            &[
                "lt-to-lte",
                "and-to-or",
                "integer-plus-one",
                "true-to-false",
            ],
        ),
    ] {
        let source = wrap(body);
        let out = engine
            .generate(vec![adlc_mutator::Input {
                file: "probe.py".into(),
                bytes: source.as_bytes().to_vec(),
                lines: None,
            }])
            .unwrap();
        assert!(
            out.skipped.is_empty() && out.unmatched.is_empty(),
            "{source:?}"
        );
        let rules: Vec<_> = out.mutants.iter().map(|m| m.rule.as_str()).collect();
        for rule in expect {
            assert!(rules.contains(rule), "{source:?} needs {rule}: {rules:?}");
        }
        for rule in none_of {
            assert!(
                !rules.contains(rule),
                "{source:?} must not have {rule}: {rules:?}"
            );
        }
        assert!(
            out.mutants.iter().all(|m| m.outcome == "pending"),
            "{source:?}"
        );
    }
}

#[test]
fn recorded_grammar_checksum_and_sandbox_imports() {
    use sha2::{Digest, Sha256};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/python");
    let recorded = std::fs::read_to_string(dir.join("grammars.sha256")).unwrap();
    assert_eq!(recorded.lines().count(), 1);
    for line in recorded.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        assert_eq!(words.len(), 2);
        let bytes = std::fs::read(dir.join(words[1])).unwrap();
        assert_eq!(adlc_evidence::lower_hex(&Sha256::digest(&bytes)), words[0]);
        assert_eq!(
            adlc_mutator::wasm::inspect(&bytes).unwrap(),
            words[1].trim_end_matches(".wasm")
        );
    }
}

#[test]
fn only_statements_in_function_bodies_are_code() {
    let source = "\"\"\"Fees.\"\"\"\nimport math\n\nRATE = 2\n\n\nclass Fee:\n    rate: int = 3\n\n    def total(self, weight: int) -> int:\n        base = weight * self.rate\n        if base < 1:\n            return 0\n        return base\n\n\n@decorate\nasync def fetch() -> None:\n    await go()\n\n\nitems = [x + 1 for x in range(3)]\n";
    let out = adlc_packs::mutation::builtin("python")
        .unwrap()
        .generate(vec![adlc_mutator::Input {
            file: "fee.py".into(),
            bytes: source.as_bytes().to_vec(),
            lines: None,
        }])
        .unwrap();
    // The docstring, imports, module constants, the class body, the signatures and the
    // module-level comprehension are no code.
    assert_eq!(
        out.code_lines["fee.py"].iter().copied().collect::<Vec<_>>(),
        [11, 12, 13, 14, 19]
    );
}

#[test]
fn only_a_mutant_run_keeps_python_from_writing_bytecode() {
    use adlc_packs::command::{Kind, Limits, run_test};
    if adlc_conformance::test_env::skip_without_program(
        "python_pack::only_a_mutant_run_keeps_python_from_writing_bytecode",
        "python3",
        &["--version"],
        "Install Python 3 and put it first on PATH.",
    ) {
        return;
    }
    let scratch = adlc_conformance::target_scratch!("python-mutant-env");
    std::fs::write(scratch.path.join("fees.py"), "RATE = 2\n").unwrap();
    // The run imports the module, so Python writes its bytecode unless the setting says no.
    let command = "python3 -c \"import sys; sys.path.insert(0, '.'); import fees\"";
    let cache = scratch.path.join("__pycache__");
    for (kind, writes) in [
        (Kind::Mutant, false),
        (Kind::Baseline, true),
        (Kind::Test, true),
    ] {
        let _ = std::fs::remove_dir_all(&cache);
        let limits = Limits {
            kind,
            ..Limits::default()
        };
        assert!(
            run_test(&scratch.path, command, &limits).unwrap().passed(),
            "{kind:?}"
        );
        assert_eq!(cache.exists(), writes, "{kind:?}");
    }
}
