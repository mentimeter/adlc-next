use super::pack_tools;

#[test]
fn doctor_static_checks_explain_script_override_and_default_without_running() {
    for script in ["typecheck:affected", "typecheck"] {
        let top = crate::testutil::temp_dir("doctor-static-checks");
        let write = |path: &str, text: &str| std::fs::write(top.join(path), text).unwrap();
        let git = |args: &[&str]| {
            crate::testutil::git(&top, args).unwrap();
        };
        let lines = || super::static_check_lines(&top, false).unwrap();
        assert!(lines().is_empty());
        git(&["init", "-q"]);
        write(
            "package.json",
            &format!(r#"{{"scripts":{{"{script}":"node does-not-exist.mjs"}}}}"#),
        );
        write("pnpm-lock.yaml", "");
        assert!(lines()[0].ends_with("(pack default)"));
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Add script",
        ]);
        assert_eq!(
            lines(),
            [
                format!(
                    "static-check typescript/typecheck: pnpm run {script} (package.json script {script})"
                ),
                "static-check typescript/security-lint: adlc-lint lint.json (pack default)"
                    .to_owned()
            ],
            "{script}"
        );
        write(".npmrc", "fund=false\n");
        assert!(
            lines()[0].contains("pack default; package manager settings changed"),
            "{script}: {:?}",
            lines()
        );
        std::fs::remove_file(top.join(".npmrc")).unwrap();
        write(
            "package.json",
            &format!(r#"{{"scripts":{{"{script}":"node other.mjs"}}}}"#),
        );
        assert!(lines()[0].ends_with("(pack default)"), "{script}");
        std::fs::create_dir(top.join(".adlc")).unwrap();
        write(
            ".adlc/config.json",
            r#"{"staticChecks":{"typescript/typecheck":"node --version"}}"#,
        );
        assert_eq!(
            lines()[0],
            "static-check typescript/typecheck: node --version (.adlc/config.json staticChecks)",
            "{script}"
        );
    }
}

#[test]
fn doctor_run_static_checks_dry_runs_overrides_and_names_a_broken_one_contract() {
    let top = crate::testutil::temp_dir("doctor-static-dry-run");
    let write = |path: &str, text: &str| std::fs::write(top.join(path), text).unwrap();
    let init = adlc_conformance::test_env::git()
        .args(["init", "-q"])
        .current_dir(&top)
        .status()
        .unwrap();
    assert!(init.success());
    write("package.json", "{}");
    std::fs::create_dir(top.join(".adlc")).unwrap();
    // Plain `git` prints its usage text and exits 1, like `tsc` without its project flags.
    write(
        ".adlc/config.json",
        r#"{"staticChecks":{"typescript/typecheck":"git","typescript/security-lint":"git --version"}}"#,
    );
    let lines = super::static_check_lines(&top, false).unwrap();
    assert!(
        lines
            .iter()
            .all(|line| !line.starts_with("static-check-run")),
        "{lines:?}"
    );
    let lines = super::static_check_lines(&top, true).unwrap();
    let broken = lines
        .iter()
        .find(|line| line.starts_with("static-check-run typescript/typecheck: broken:"))
        .unwrap_or_else(|| panic!("{lines:?}"));
    for text in [
        "exit code 1",
        "test-first refuses it",
        "`git`",
        "`.adlc/config.json` `staticChecks` entry `typescript/typecheck`",
    ] {
        assert!(broken.contains(text), "{broken}");
    }
    assert!(
        lines.contains(&"static-check-run typescript/security-lint: ok".to_owned()),
        "{lines:?}"
    );
    write(
        ".adlc/config.json",
        r#"{"staticChecks":{"typescript/typecheck":"git --version"}}"#,
    );
    let lines = super::static_check_lines(&top, true).unwrap();
    let runs: Vec<_> = lines
        .iter()
        .filter(|line| line.starts_with("static-check-run"))
        .collect();
    assert_eq!(
        runs,
        ["static-check-run typescript/typecheck: ok"],
        "{lines:?}"
    );
}

#[test]
fn doctor_pack_tools_checks_only_detected_packs_and_never_runs_commands() {
    let top = crate::testutil::temp_dir("doctor-pack-tools");
    let tool = "node_modules/typescript/bin/tsc";
    let has_file = |path: &std::path::Path| path == top.join("package.json");
    assert!(pack_tools(&top, |_| false, |_| false).unwrap().is_empty());
    let lines = pack_tools(&top, has_file, |command| {
        assert!(command.starts_with("node "), "{command}");
        false
    })
    .unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("pack-tools typescript: missing: "));
    for text in [tool, "node", "on PATH", "Fix:", "npm ci"] {
        assert!(lines[0].contains(text), "{lines:?}");
    }
    assert_eq!(
        pack_tools(
            &top,
            |path| has_file(path) || path == top.join(tool),
            |_| true
        )
        .unwrap(),
        ["pack-tools typescript: ok"]
    );
    let lines = pack_tools(&top, |path| path == top.join("Cargo.toml"), |_| false).unwrap();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("pack-tools rust: missing: cargo on PATH. Fix: "));
}

#[test]
fn doctor_pack_tools_accepts_a_nested_package_and_names_it_when_missing() {
    let top = crate::testutil::temp_dir("doctor-nested-tools");
    let write = |path: &str, text: &str| {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let dependency = r#"{"devDependencies":{"typescript":"*"}}"#;
    write("package.json", r#"{"private":true}"#);
    write("pkg/package.json", dependency);
    let lines = pack_tools(&top, std::path::Path::is_file, |_| true).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("pack-tools typescript: missing: "),
        "{lines:?}"
    );
    assert!(lines[0].contains("`pkg`"), "{lines:?}");
    assert!(lines[0].contains("not at the root"), "{lines:?}");
    // (case, the `bin` field of the installed package, its files, ok)
    let installs: [(&str, &str, &[&str], bool); 5] = [
        ("tsc", r#"{"tsc":"bin/tsc"}"#, &["bin/tsc"], true),
        (
            "a single tsc6",
            r#"{"tsc6":"bin/tsc6"}"#,
            &["bin/tsc6"],
            true,
        ),
        (
            "two tsc entries",
            r#"{"tsc6":"bin/tsc6","tsc7":"bin/tsc7"}"#,
            &["bin/tsc6", "bin/tsc7"],
            false,
        ),
        (
            "a path out of the package",
            r#"{"tsc6":"../tsc6"}"#,
            &[],
            false,
        ),
        ("no package file", "", &["bin/tsc6"], false),
    ];
    for (case, bin, files, ok) in installs {
        let package = top.join("pkg/node_modules/typescript");
        let _ = std::fs::remove_dir_all(&package);
        if !bin.is_empty() {
            write(
                "pkg/node_modules/typescript/package.json",
                &format!(r#"{{"name":"@example/typescript6","bin":{bin}}}"#),
            );
        }
        for file in files {
            write(&format!("pkg/node_modules/typescript/{file}"), "");
        }
        let lines = pack_tools(&top, std::path::Path::is_file, |_| true).unwrap();
        assert_eq!(
            lines == ["pack-tools typescript: ok"],
            ok,
            "{case}: {lines:?}"
        );
    }
}

#[test]
fn doctor_run_static_checks_dry_runs_a_files_command_with_tracked_files() {
    let top = crate::testutil::temp_dir("doctor-static-files");
    let write = |path: &str, text: &str| {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let git = |args: &[&str]| {
        crate::testutil::git(&top, args).unwrap();
    };
    git(&["init", "-q"]);
    write("package.json", "{}");
    std::fs::create_dir(top.join(".adlc")).unwrap();
    write(
        ".adlc/config.json",
        r#"{"staticChecks":{"typescript/typecheck":"git ls-files --error-unmatch {files}"}}"#,
    );
    let run = |lines: Vec<String>| {
        lines
            .into_iter()
            .find(|line| line.starts_with("static-check-run typescript/typecheck:"))
            .unwrap()
    };
    let line = run(super::static_check_lines(&top, true).unwrap());
    assert!(line.contains("not run: it uses {files}"), "{line}");
    assert!(line.contains("tracks no file"), "{line}");
    write("src/a.ts", "export const a = 1;\n");
    git(&["add", "src/a.ts"]);
    // The dry run passes tracked files, so `git ls-files --error-unmatch` finds them.
    assert_eq!(
        run(super::static_check_lines(&top, true).unwrap()),
        "static-check-run typescript/typecheck: ok"
    );
}

#[test]
fn doctor_warns_when_mutation_cannot_find_the_coverage_tools() {
    use adlc_packs::mutation::CoverageTools;
    let top = crate::testutil::temp_dir("doctor-mutation-coverage");
    let rust = |path: &std::path::Path| path == top.join("Cargo.toml");
    let node = |path: &std::path::Path| path == top.join("package.json");
    let missing = || CoverageTools::Missing {
        programs: vec!["llvm-profdata".into(), "llvm-cov".into()],
        fix: "Run `rustup component add llvm-tools`.".into(),
    };
    for (name, is_file, tools, expected) in [
        (
            "a Rust repository without the tools",
            &rust as &dyn Fn(&std::path::Path) -> bool,
            missing(),
            vec![
                "mutation-coverage rust: warning: llvm-profdata and llvm-cov not found, so mutation cannot measure which tests reach a mutant. A mutant that the switched build cannot decide then runs every test of its command, which can take hours. Fix: Run `rustup component add llvm-tools`.",
            ],
        ),
        (
            "a Rust repository with the tools",
            &rust,
            CoverageTools::Found,
            vec!["mutation-coverage rust: ok"],
        ),
        // A pack without a coverage form has no line.
        (
            "a pack without a coverage form",
            &node,
            CoverageTools::NoForm,
            vec![],
        ),
        (
            "no detected pack",
            &|_: &std::path::Path| false,
            missing(),
            vec![],
        ),
    ] {
        let lines = super::mutation_coverage_lines(&top, is_file, |_| tools.clone()).unwrap();
        assert_eq!(lines, expected, "{name}");
    }
}

#[test]
fn doctor_warns_when_a_code_file_is_outside_every_test_scope() {
    let warning = |files: &str| {
        format!(
            "mutation-scopes: warning: no test.scopes entry covers {files}. A change to them runs every mutant with test.command (`cargo test --offline`), the whole suite, which can take hours. The mutation result names this in testCommandFallback. Fix: add a test.scopes entry that covers them."
        )
    };
    let data_warning = |files: &str| {
        format!(
            "mutation-scopes: warning: no test.scopes entry covers {files}. A change to them runs test.command (`cargo test --offline`), the whole suite. Fix: add a test.scopes entry that covers them."
        )
    };
    let mixed_warning = |files: &str| {
        format!(
            "mutation-scopes: warning: no test.scopes entry covers {files}. A change to a code file runs every mutant with test.command (`cargo test --offline`), the whole suite, which can take hours. The mutation result names this in testCommandFallback. A change to a data file runs test.command (`cargo test --offline`), the whole suite. Fix: add a test.scopes entry that covers them."
        )
    };
    let scope =
        |path: &str| serde_json::json!({"paths":[path],"command":"cargo test --offline -p a"});
    let config = |scopes: Vec<serde_json::Value>| {
        Some(serde_json::json!({"test":{"command":"cargo test --offline","scopes":scopes}}))
    };
    let data_config = |scopes: Vec<serde_json::Value>| {
        Some(
            serde_json::json!({"test":{"command":"cargo test --offline","dataFiles":["data/**/*.jsonl"],"scopes":scopes}}),
        )
    };
    let ci_config = |scopes: Vec<serde_json::Value>, globs: &[&str]| {
        Some(serde_json::json!({"test":{
            "command":"cargo test --offline",
            "broadTests":"ci",
            "ciChecks":["tests"],
            "ciOnlyPaths":globs,
            "scopes":scopes,
        }}))
    };
    let data_ci_config = |scopes: Vec<serde_json::Value>, globs: &[&str]| {
        Some(serde_json::json!({"test":{
            "command":"cargo test --offline",
            "broadTests":"ci",
            "ciChecks":["tests"],
            "ciOnlyPaths":globs,
            "dataFiles":["data/**/*.jsonl"],
            "scopes":scopes,
        }}))
    };
    let ok = |count: usize| {
        Some(format!(
            "mutation-scopes: ok ({count} test.scopes entries cover every code file and data file)"
        ))
    };
    let non_code = |paths: &str, command: &str| {
        Some(format!(
            "non-code-scope: warning: test.scopes paths {paths} map to the broad command `{command}`. A change to them runs whole packages or the whole suite. Fix: give those paths their own scope with a command that names the tests that read them."
        ))
    };
    let path_scope =
        |paths: Vec<&str>, command: &str| serde_json::json!({"paths": paths, "command": command});
    for (name, config, mutation, scope_warning) in [
        ("no config", None, None, None),
        (
            "a test command without scopes",
            Some(serde_json::json!({"test":{"command":"cargo test --offline"}})),
            None,
            None,
        ),
        (
            "scopes that cover every code file",
            config(vec![scope("a/**"), scope("b/**"), scope("c/src/**")]),
            ok(3),
            None,
        ),
        // A test file and a file that no pack owns need no scope.
        (
            "one scope that leaves code files out",
            config(vec![scope("a/**")]),
            Some(warning(
                "2 code files, such as `b/src/lib.rs`, `c/src/lib.rs`",
            )),
            None,
        ),
        (
            "scopes that leave one code file out",
            config(vec![scope("a/**"), scope("b/**")]),
            Some(warning("1 code file, such as `c/src/lib.rs`")),
            None,
        ),
        (
            "a data file without a scope",
            data_config(vec![scope("a/**"), scope("b/**"), scope("c/src/**")]),
            Some(data_warning("1 data file, such as `data/vectors.jsonl`")),
            None,
        ),
        (
            "a data file in a scope",
            data_config(vec![
                scope("a/**"),
                scope("b/**"),
                scope("c/src/**"),
                scope("data/**"),
            ]),
            ok(4),
            non_code("`data/**`", "cargo test --offline -p a"),
        ),
        (
            "a code file and a data file without a scope",
            data_config(vec![scope("a/**"), scope("b/**")]),
            Some(mixed_warning(
                "1 code file and 1 data file, such as `c/src/lib.rs`, `data/vectors.jsonl`",
            )),
            None,
        ),
        // A CI-only code file needs no scope; CI runs its tests.
        (
            "a code file that test.ciOnlyPaths matches needs no scope",
            ci_config(vec![scope("a/**"), scope("b/**")], &["c/**"]),
            ok(2),
            None,
        ),
        (
            "a CI-only code file does not hide an uncovered code file",
            ci_config(vec![scope("a/**")], &["b/**"]),
            Some(warning("1 code file, such as `c/src/lib.rs`")),
            None,
        ),
        // Test data stays in the count, also when a CI-only glob matches it.
        (
            "test data that test.ciOnlyPaths matches still needs a scope",
            data_ci_config(
                vec![scope("a/**"), scope("b/**"), scope("c/src/**")],
                &["data/**"],
            ),
            Some(data_warning("1 data file, such as `data/vectors.jsonl`")),
            None,
        ),
        (
            "a non-code scope with a broad command",
            config(vec![
                scope("a/**"),
                scope("b/**"),
                scope("c/src/**"),
                path_scope(vec!["docs/**"], "cargo test --offline -p a"),
            ]),
            ok(4),
            non_code("`docs/**`", "cargo test --offline -p a"),
        ),
        (
            "the same non-code paths with an --exact command",
            config(vec![
                scope("a/**"),
                scope("b/**"),
                scope("c/src/**"),
                path_scope(
                    vec!["docs/**"],
                    "cargo test --offline -p a -- --exact docs_read",
                ),
            ]),
            ok(4),
            None,
        ),
        (
            "the same non-code paths with a test filter",
            config(vec![
                scope("a/**"),
                scope("b/**"),
                scope("c/src/**"),
                path_scope(vec!["docs/**"], "cargo test --offline -p a docs::"),
            ]),
            ok(4),
            None,
        ),
        (
            "a code scope with a broad command",
            config(vec![path_scope(vec!["a/**"], "cargo test --offline -p a")]),
            Some(warning(
                "2 code files, such as `b/src/lib.rs`, `c/src/lib.rs`",
            )),
            None,
        ),
        (
            "a mixed scope with a whole top-level non-code folder",
            config(vec![
                path_scope(vec!["a/**", "docs/**"], "cargo test --offline -p a"),
                scope("b/**"),
                scope("c/src/**"),
            ]),
            ok(3),
            non_code("`docs/**`", "cargo test --offline -p a"),
        ),
        // Two entries with different commands that cover one tracked file both run for it.
        (
            "overlapping scopes",
            config(vec![
                scope("a/**"),
                scope("b/**"),
                scope("c/src/**"),
                path_scope(vec!["a/src/**"], "cargo test --offline -p a --lib"),
            ]),
            ok(4),
            Some(
                "overlapping-scopes: note: test.scopes[0] and test.scopes[3] both cover 1 tracked file, such as `a/src/lib.rs`. A change to them runs both `cargo test --offline -p a` and `cargo test --offline -p a --lib`. Fix: none when both commands should run; otherwise narrow the paths of one entry."
                    .to_owned(),
            ),
        ),
        // A templated entry covers each value of its placeholder.
        (
            "a templated scope",
            config(vec![
                path_scope(vec!["{name}/src/**"], "cargo test --offline -p {name}"),
                path_scope(
                    vec!["{name}/tests/**"],
                    "cargo test --offline -p {name} --tests",
                ),
            ]),
            ok(2),
            None,
        ),
        (
            "a mixed scope with a nested non-code folder",
            config(vec![
                path_scope(
                    vec!["a/**", "docs/decisions/**"],
                    "cargo test --offline -p a",
                ),
                scope("b/**"),
                scope("c/src/**"),
            ]),
            ok(3),
            None,
        ),
    ] {
        let top = crate::testutil::temp_repo("doctor-mutation-scopes");
        for (path, text) in [
            ("Cargo.toml", "[package]\nname = \"synthetic\"\n"),
            ("a/src/lib.rs", "pub fn a() {}\n"),
            ("b/src/lib.rs", "pub fn b() {}\n"),
            ("c/src/lib.rs", "pub fn c() {}\n"),
            ("c/tests/it.rs", "#[test]\nfn it() {}\n"),
            ("data/vectors.jsonl", "{\"id\":\"one\"}\n"),
            ("docs/guide.md", "Guide.\n"),
            ("docs/decisions/note.md", "Decision.\n"),
            ("notes.txt", "notes\n"),
        ] {
            std::fs::create_dir_all(top.join(path).parent().unwrap()).unwrap();
            std::fs::write(top.join(path), text).unwrap();
        }
        if let Some(config) = config {
            std::fs::create_dir_all(top.join(".adlc")).unwrap();
            std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        }
        crate::testutil::git(&top, &["add", "."]).unwrap();
        assert_eq!(super::mutation_scope_line(&top), mutation, "{name}");
        let mut lines = super::non_code_scope_lines(&top);
        lines.extend(super::overlapping_scope_lines(&top));
        assert_eq!(
            lines,
            scope_warning.into_iter().collect::<Vec<_>>(),
            "{name}"
        );
    }

    // A workspace package with a test script is covered by the package command that mutation
    // derives when `test.command` limits itself to the change. Other commands derive nothing.
    let workspace_warning = format!(
        "mutation-scopes: warning: no test.scopes entry covers 1 code file, such as `{file}`. A change to them runs every mutant with test.command (`pnpm test`), the whole suite, which can take hours. The mutation result names this in testCommandFallback. Fix: add a test.scopes entry that covers them.",
        file = "apps/web/src/page.ts"
    );
    let notest_warning = format!(
        "mutation-scopes: warning: no test.scopes entry covers 1 code file, such as `{file}`. A change to them runs every mutant with test.command (`pnpm test`), the whole suite, which can take hours. The mutation result names this in testCommandFallback. Fix: add a test.scopes entry that covers them.",
        file = "apps/notest/src/util.ts"
    );
    let wscopes = serde_json::json!([
        {"paths":["docs/**"],"command":"pnpm test"},
        {"paths":["notes/**"],"command":"pnpm test"}
    ]);
    for (name, root_test, files, expected) in [
        (
            "an affected test command covers a package with a test script",
            "turbo run test --affected",
            &["apps/web/src/page.ts"][..],
            ok(2),
        ),
        (
            "an affected test command leaves a package without a test script uncovered",
            "turbo run test --affected",
            &["apps/web/src/page.ts", "apps/notest/src/util.ts"][..],
            Some(notest_warning),
        ),
        (
            "a plain test command derives no package command",
            "turbo run test",
            &["apps/web/src/page.ts"][..],
            Some(workspace_warning),
        ),
    ] {
        let top = crate::testutil::temp_repo("doctor-mutation-scopes-workspace");
        for (path, text) in [
            (
                "package.json",
                format!("{{\"name\":\"root\",\"scripts\":{{\"test\":\"{root_test}\"}}}}"),
            ),
            (
                "pnpm-workspace.yaml",
                "packages:\n  - 'apps/*'\n".to_owned(),
            ),
            (
                "apps/web/package.json",
                r#"{"name":"web","scripts":{"test":"vitest run"}}"#.to_owned(),
            ),
            (
                "apps/notest/package.json",
                r#"{"name":"notest","scripts":{"build":"tsc"}}"#.to_owned(),
            ),
            (
                ".adlc/config.json",
                serde_json::json!({"test":{"command":"pnpm test","scopes":wscopes}}).to_string(),
            ),
        ]
        .into_iter()
        .chain(
            files
                .iter()
                .map(|file| (*file, "export const value = 1;\n".to_owned())),
        ) {
            let path = top.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        crate::testutil::git(&top, &["add", "."]).unwrap();
        assert_eq!(super::mutation_scope_line(&top), expected, "{name}");
    }
}

#[test]
fn doctor_names_the_python_checks_that_head_configures_and_their_missing_tools() {
    let none = "not run: HEAD has no";
    // The `pyproject.toml` at HEAD, the line of each check, and what pack-tools finds
    // missing when no program is on PATH.
    let rows: [(&str, [&str; 1], &str); 3] = [
        (
            "[project]\nname = \"shop\"\n",
            [none],
            "pack-tools python: ok",
        ),
        (
            "[tool.ruff.lint]\nselect = [\"E\"]\n\n[tool.mypy]\nstrict = true\n",
            [none],
            "pack-tools python: ok",
        ),
        (
            "[tool.ruff]\n[tool.ruff.format]\n[tool.mypy]\nfiles = [\"src\"]\n",
            ["mypy (pack default)"],
            "mypy on PATH",
        ),
    ];
    for (pyproject, checks, tools) in rows {
        let top = crate::testutil::temp_dir("doctor-python-checks");
        let git = |args: &[&str]| {
            crate::testutil::git(&top, args).unwrap();
        };
        git(&["init", "-q"]);
        std::fs::write(top.join("pyproject.toml"), pyproject).unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Add pyproject",
        ]);
        let lines = super::static_check_lines(&top, true).unwrap();
        for (check, want) in ["mypy"].iter().zip(checks) {
            let line = lines
                .iter()
                .find(|line| line.starts_with(&format!("static-check python/{check}: ")))
                .unwrap_or_else(|| panic!("{pyproject}: {lines:?}"));
            assert!(line.contains(want), "{pyproject}: {line}");
            if want == none {
                assert!(
                    line.contains(&format!("set staticChecks python/{check}")),
                    "{line}"
                );
            }
        }
        // The dry run runs no pack default.
        assert!(
            lines
                .iter()
                .all(|line| !line.starts_with("static-check-run")),
            "{lines:?}"
        );
        let tools_lines = pack_tools(
            &top,
            |path| path == top.join("pyproject.toml"),
            |command| !command.starts_with("ruff") && !command.starts_with("mypy"),
        )
        .unwrap();
        let line = tools_lines
            .iter()
            .find(|line| line.starts_with("pack-tools python:"))
            .unwrap_or_else(|| panic!("{tools_lines:?}"));
        assert!(line.contains(tools), "{pyproject}: {line}");
    }
}

#[test]
fn doctor_names_the_checks_that_a_repository_declares_when_a_pack_steps_aside() {
    let check = |name: &str, kind: &str| serde_json::json!({"name": name, "kind": kind, "command": "synthetic-check {files}"});
    // The name, the root marker, the repository checks, whether the config names its own test
    // files, and the kinds that the note names as missing, or `None` for no note.
    type Row = (
        &'static str,
        Option<&'static str>,
        Vec<serde_json::Value>,
        bool,
        Option<&'static [&'static str]>,
    );
    let rows: [Row; 6] = [
        ("no marker", None, Vec::new(), false, None),
        (
            "deno.json and no checks",
            Some("deno.json"),
            Vec::new(),
            false,
            Some(&["format", "lint"]),
        ),
        (
            "deno.jsonc and a format check",
            Some("deno.jsonc"),
            vec![check("fmt", "format")],
            false,
            Some(&["lint"]),
        ),
        (
            "deno.json and both checks",
            Some("deno.json"),
            vec![check("fmt", "format"), check("lint", "lint")],
            false,
            Some(&[]),
        ),
        (
            "deno.json, both checks and test files",
            Some("deno.json"),
            vec![check("fmt", "format"), check("lint", "lint")],
            true,
            Some(&[]),
        ),
        (
            "no marker and both checks",
            None,
            vec![check("fmt", "format"), check("lint", "lint")],
            false,
            None,
        ),
    ];
    for (name, marker, checks, files, missing) in rows {
        let top = crate::testutil::temp_repo("doctor-set-aside");
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join("src/main.ts"), "export const a = 1;\n").unwrap();
        if let Some(marker) = marker {
            std::fs::write(top.join(marker), "{}\n").unwrap();
        }
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        let mut config = serde_json::json!({"repositoryChecks": checks});
        if files {
            config["test"] =
                serde_json::json!({"command": "synthetic-test", "files": ["**/*_test.ts"]});
        }
        std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        let lines = super::static_check_lines(&top, false).unwrap();
        let note = lines
            .iter()
            .find(|line| line.starts_with("typescript: note:"));
        match (note, missing) {
            (None, None) => {}
            (Some(note), Some(missing)) => {
                assert!(note.contains(marker.unwrap()), "{name}: {note}");
                for kind in ["format", "lint"] {
                    let named = note.contains(&format!("\"kind\": \"{kind}\""));
                    assert_eq!(named, missing.contains(&kind), "{name}: {note}");
                }
                assert_eq!(note.contains("test.files"), !files, "{name}: {note}");
            }
            (note, _) => panic!("{name}: expected {missing:?}, got {note:?}"),
        }
    }
}

#[test]
fn doctor_prints_covers_relations_and_warns_when_two_checks_compile_the_same_code() {
    // name, repositoryChecks, expected covers line, expected warning keys.
    type Row = (
        &'static str,
        serde_json::Value,
        Option<&'static str>,
        Option<(&'static str, &'static str)>,
    );
    let rows: [Row; 8] = [
        (
            "a repository check covers rust/check",
            serde_json::json!([{
                "name": "clippy",
                "command": "cargo clippy --all-targets",
                "covers": ["rust/check"]
            }]),
            Some("covers: repository/clippy covers rust/check"),
            None,
        ),
        (
            "a cargo clippy check without covers warns",
            serde_json::json!([{
                "name": "clippy",
                "command": "cargo clippy --all-targets"
            }]),
            None,
            Some(("rust/check", "repository/clippy")),
        ),
        (
            "a cargo clippy check with covers does not warn",
            serde_json::json!([{
                "name": "clippy",
                "command": "cargo clippy --all-targets",
                "covers": ["rust/check"]
            }]),
            Some("covers: repository/clippy covers rust/check"),
            None,
        ),
        (
            "unrelated repository checks do not warn",
            serde_json::json!([
                {"name": "format", "kind": "format", "command": "npx prettier --check {files}"},
                {"name": "docs", "command": "make docs"}
            ]),
            None,
            None,
        ),
        (
            "a transitively covered check does not warn",
            serde_json::json!([
                {"name": "clippy", "command": "cargo clippy --all-targets", "covers": ["repository/strict"]},
                {"name": "strict", "command": "cargo clippy --all-targets -- -D warnings", "covers": ["rust/check"]}
            ]),
            Some("covers: repository/strict covers rust/check"),
            None,
        ),
        (
            "npm run lint and npm run test do not warn",
            serde_json::json!([
                {"name": "lint", "command": "npm run lint"},
                {"name": "test", "command": "npm run test"}
            ]),
            None,
            None,
        ),
        (
            "narrowed cargo clippy checks for two packages do not warn",
            serde_json::json!([
                {"name": "a", "command": "cargo clippy -p a"},
                {"name": "b", "command": "cargo clippy -p b"}
            ]),
            None,
            None,
        ),
        (
            "a narrowed cargo clippy check for one package does not warn against rust/check",
            serde_json::json!([{
                "name": "clippy",
                "command": "cargo clippy -p foo"
            }]),
            None,
            None,
        ),
    ];
    for (name, repository_checks, covers_line, warning) in rows {
        let top = crate::testutil::temp_repo("doctor-covers");
        std::fs::write(top.join("Cargo.toml"), "[package]\nname = \"synthetic\"\n").unwrap();
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            serde_json::json!({"repositoryChecks": repository_checks}).to_string(),
        )
        .unwrap();
        let lines = super::static_check_lines(&top, false).unwrap();
        let covers: Vec<&String> = lines
            .iter()
            .filter(|line| line.starts_with("covers: ") && !line.starts_with("covers: warning:"))
            .collect();
        match covers_line {
            Some(expected) => assert!(
                covers.iter().any(|line| line.as_str() == expected),
                "{name}: {expected} missing in {lines:?}"
            ),
            None => assert!(covers.is_empty(), "{name}: {lines:?}"),
        }
        let warnings: Vec<&String> = lines
            .iter()
            .filter(|line| line.starts_with("covers: warning:"))
            .collect();
        match warning {
            Some((a, b)) => {
                assert_eq!(warnings.len(), 1, "{name}: {warnings:?}");
                let expected = format!(
                    "covers: warning: {a} and {b} both compile the code; neither covers the other. Fix: add \"covers\": [\"{a}\"] to the one that checks at least as much in .adlc/config.json, or to the pack check."
                );
                assert_eq!(warnings[0].as_str(), expected, "{name}: {warnings:?}");
            }
            None => assert!(warnings.is_empty(), "{name}: {warnings:?}"),
        }
    }
}
