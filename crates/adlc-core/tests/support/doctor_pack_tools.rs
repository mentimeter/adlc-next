use super::pack_tools;

#[test]
fn doctor_static_checks_explain_script_override_and_default_without_running() {
    use std::process::Command;
    let top = crate::testutil::temp_dir("doctor-static-checks");
    let write = |path, text| std::fs::write(top.join(path), text).unwrap();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .args(args)
            .current_dir(&top)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    let lines = || super::static_check_lines(&top, false).unwrap();
    assert!(lines().is_empty());
    git(&["init", "-q"]);
    write(
        "package.json",
        r#"{"scripts":{"typecheck:affected":"node does-not-exist.mjs"}}"#,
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
            "static-check typescript/typecheck: pnpm run typecheck:affected (package.json script typecheck:affected)",
            "static-check typescript/security-lint: adlc-lint lint.json (pack default)"
        ]
    );
    write(".npmrc", "fund=false\n");
    assert!(
        lines()[0].contains("pack default; package manager settings changed"),
        "{:?}",
        lines()
    );
    std::fs::remove_file(top.join(".npmrc")).unwrap();
    write(
        "package.json",
        r#"{"scripts":{"typecheck:affected":"node other.mjs"}}"#,
    );
    assert!(lines()[0].ends_with("(pack default)"));
    std::fs::create_dir(top.join(".adlc")).unwrap();
    write(
        ".adlc/config.json",
        r#"{"staticChecks":{"typescript/typecheck":"node --version"}}"#,
    );
    assert_eq!(
        lines()[0],
        "static-check typescript/typecheck: node --version (.adlc/config.json staticChecks)"
    );
}

#[test]
fn doctor_run_static_checks_dry_runs_overrides_and_names_a_broken_one_contract() {
    let top = crate::testutil::temp_dir("doctor-static-dry-run");
    let write = |path: &str, text: &str| std::fs::write(top.join(path), text).unwrap();
    let init = std::process::Command::new("git")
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
