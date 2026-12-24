//! Repository checks at static checks and, for a format or lint check, at test-first, and static
//! checks that fail the same way on the run base (contract §11.1, "Repository checks", and §6,
//! "Static checks that failed on the base").
//!
//! The fixtures are synthetic: the check is a short script that fails when a file holds
//! the word `bad`.
//!
//! Both cases run a shell script, so the whole module is Unix only.
#![cfg(unix)]

use super::{Scenario, support};
use adlc_packs::steps::{self, Verdict};
use serde_json::json;

const CHECK: &str = "#!/bin/sh\nfor file in docs/owners.txt docs/extra.txt; do\n  if grep -q bad \"$file\" 2>/dev/null; then\n    echo \"error: $file names no owner\"\n    failed=1\n  fi\ndone\nexit \"${failed:-0}\"\n";

/// One row: the name, the `paths` of the check or `None`, its `covers` or `None`, the
/// files at the run base, the files that the change writes, whether the check runs, whether
/// `rust/check` runs, and the result: `pass`, `refuse` (the builder fixes it) or `base`
/// (the owner decides).
type Row = (
    &'static str,
    Option<serde_json::Value>,
    Option<serde_json::Value>,
    &'static [(&'static str, &'static str)],
    &'static [(&'static str, &'static str)],
    bool,
    bool,
    &'static str,
);

#[test]
fn repository_checks_run_for_matching_paths_and_base_failures_go_to_the_owner() {
    let rows: [Row; 9] = [
        (
            "matching paths run the check",
            Some(json!(["docs/**"])),
            None,
            &[("docs/owners.txt", "ok\n")],
            &[("docs/notes.md", "Synthetic notes.\n")],
            true,
            false,
            "pass",
        ),
        (
            "other paths skip the check",
            Some(json!(["docs/**"])),
            None,
            &[("docs/owners.txt", "bad\n")],
            &[("notes/plan.md", "Synthetic notes.\n")],
            false,
            false,
            "pass",
        ),
        (
            "no paths run the check for every change",
            None,
            None,
            &[("docs/owners.txt", "ok\n")],
            &[("notes/plan.md", "Synthetic notes.\n")],
            true,
            false,
            "pass",
        ),
        (
            "a failure only on the branch refuses",
            Some(json!(["docs/**"])),
            None,
            &[("docs/owners.txt", "ok\n")],
            &[("docs/owners.txt", "bad\n")],
            true,
            false,
            "refuse",
        ),
        (
            "a new failure beside an old one refuses",
            Some(json!(["docs/**"])),
            None,
            &[("docs/owners.txt", "bad\n")],
            &[("docs/extra.txt", "bad\n")],
            true,
            false,
            "refuse",
        ),
        (
            "the same failure on the base goes to the owner",
            Some(json!(["docs/**"])),
            None,
            &[("docs/owners.txt", "bad\n")],
            &[("docs/notes.md", "Synthetic notes.\n")],
            true,
            false,
            "base",
        ),
        (
            "a covers check replaces the pack check",
            None,
            Some(json!(["rust/check"])),
            &[("docs/owners.txt", "ok\n")],
            &[
                ("docs/notes.md", "Synthetic notes.\n"),
                ("src/lib.rs", "pub fn synthetic() {}\n"),
            ],
            true,
            false,
            "pass",
        ),
        (
            "a coverer with narrower paths leaves the pack check running",
            Some(json!(["docs/**"])),
            Some(json!(["rust/check"])),
            &[("docs/owners.txt", "ok\n")],
            &[
                ("docs/notes.md", "Synthetic notes.\n"),
                ("src/lib.rs", "pub fn synthetic() {}\n"),
            ],
            true,
            true,
            "pass",
        ),
        (
            "a covering check that fails on the base goes to the owner",
            None,
            Some(json!(["rust/check"])),
            &[("docs/owners.txt", "bad\n"), ("docs/extra.txt", "ok\n")],
            &[
                ("docs/notes.md", "Synthetic notes.\n"),
                ("src/lib.rs", "pub fn synthetic() {}\n"),
            ],
            true,
            false,
            "base",
        ),
    ];
    for (name, paths, covers, base, change, runs, rust_runs, expect) in rows {
        let s = scenario(name, paths, covers, base);
        for (path, text) in change {
            write(&s, path, text);
        }
        assert_eq!(steps::record_minimal(&s.ctx()), Verdict::Pass, "{name}");
        let mut ctx = s.ctx();
        ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::static_checks(&ctx));
        let ran = trace
            .commands
            .iter()
            .any(|command| command["id"] == "repository-owners");
        assert_eq!(ran, runs, "{name}: {:?}", trace.commands);
        let rust_ran = trace
            .commands
            .iter()
            .any(|command| command["id"] == "rust-check");
        assert_eq!(rust_ran, rust_runs, "{name}: {:?}", trace.commands);
        let on_base = trace.causes.contains(&steps::STATIC_BASE_CAUSE);
        match (expect, verdict) {
            ("pass", Verdict::Pass) => {}
            (expect @ ("refuse" | "base"), Verdict::NotReady { message, next }) => {
                assert!(
                    message.contains("Static check `repository/owners`"),
                    "{name}: {message}"
                );
                assert_eq!(on_base, expect == "base", "{name}: {message}");
                assert_eq!(
                    next.contains("fix every failed check"),
                    expect == "refuse",
                    "{name}: {next}"
                );
            }
            (expect, verdict) => panic!("{name}: expected {expect}, got {verdict:?}"),
        }
    }
}

/// One row: the name, the `kind` and `paths` of the repository check, the text of the new
/// test file, whether the check runs at test-first, and whether test-first refuses.
type TestFirstRow = (
    &'static str,
    Option<&'static str>,
    Option<serde_json::Value>,
    &'static str,
    bool,
    bool,
);

#[test]
fn a_repository_format_or_lint_check_runs_at_test_first_on_the_test_files_it_matches() {
    let clean = "#[test]\nfn missing() {}\n";
    let flagged = "#[test]\nfn missing() {}\n// FLAGGED\n";
    let rows: [TestFirstRow; 10] = [
        (
            "a formatted test passes",
            Some("format"),
            None,
            clean,
            true,
            false,
        ),
        (
            "an unformatted test refuses",
            Some("format"),
            None,
            flagged,
            true,
            true,
        ),
        (
            "matching paths run the check",
            Some("format"),
            Some(json!(["tests/**"])),
            flagged,
            true,
            true,
        ),
        (
            "other paths skip the check",
            Some("format"),
            Some(json!(["src/**"])),
            flagged,
            false,
            false,
        ),
        (
            "a clean test passes the lint check",
            Some("lint"),
            None,
            clean,
            true,
            false,
        ),
        (
            "a lint check that names a test file refuses",
            Some("lint"),
            None,
            flagged,
            true,
            true,
        ),
        (
            "a lint check with matching paths refuses",
            Some("lint"),
            Some(json!(["tests/**"])),
            flagged,
            true,
            true,
        ),
        (
            "a lint check with other paths does not run",
            Some("lint"),
            Some(json!(["src/**"])),
            flagged,
            false,
            false,
        ),
        (
            "a check without kind does not run",
            None,
            None,
            flagged,
            false,
            false,
        ),
        (
            "a check without kind skips matching paths too",
            None,
            Some(json!(["tests/**"])),
            flagged,
            false,
            false,
        ),
    ];
    for (name, kind, paths, test, runs, refuses) in rows {
        let s = Scenario::new(
            &format!("repository-test-first-{}", name.replace(' ', "-")),
            true,
            "test -f missing",
        );
        // The stand-in tool names each file argument that holds `FLAGGED`.
        s.script("status=0\nfor file in \"$@\"; do\n  if grep -q FLAGGED \"$file\"; then\n    echo \"$file\"\n    status=1\n  fi\ndone\nexit $status");
        let check_name = kind.unwrap_or("plain");
        let mut check = json!({"name":check_name,"command":"./check {files}"});
        if let Some(kind) = kind {
            check["kind"] = json!(kind);
        }
        if let Some(paths) = paths {
            check["paths"] = paths;
        }
        let config = json!({
            "test":{"command":"test -f missing"},
            "staticChecks":{"rust/check":"git --version"},
            "repositoryChecks":[check],
        });
        std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
        crate::support::commit_config(&s.top);
        write(&s, "tests/new.rs", test);
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::test_first(&s.ctx()));
        let id = format!("repository-{check_name}");
        let ran = trace.commands.iter().any(|command| command["id"] == id);
        assert_eq!(ran, runs, "{name}: {:?}", trace.commands);
        let key = format!("Static check `repository/{check_name}`");
        let names_file = if kind == Some("format") {
            "Unformatted test files: `tests/new.rs`."
        } else {
            "failed on changed test files.\ntests/new.rs"
        };
        match verdict {
            Verdict::NotReady { message, next } if refuses => {
                assert!(
                    message.contains(&key) && message.contains(names_file),
                    "{name}: {message}"
                );
                assert!(next.contains("./check {files}"), "{name}: {next}");
            }
            Verdict::Pass if !refuses => {}
            verdict => panic!("{name}: expected refuses={refuses}, got {verdict:?}"),
        }
    }
    // A repository lint check that covers `rust/check` runs in its place at test-first when
    // its command does not use `{files}` and it matches every test file of the pack.
    for (name, command, pack_runs) in [
        (
            "a repository lint check covers rust/check at test-first",
            "./check tests/new.rs",
            false,
        ),
        (
            "a files command cannot cover a root command",
            "./check {files}",
            true,
        ),
    ] {
        let s = Scenario::new(
            &format!(
                "repository-test-first-covers-{}",
                name.replace([' ', '/'], "-")
            ),
            true,
            "test -f missing",
        );
        s.script("status=0\nfor file in \"$@\"; do\n  if grep -q FLAGGED \"$file\"; then\n    echo \"$file\"\n    status=1\n  fi\ndone\nexit $status");
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "test -f missing"},
                "staticChecks": {"rust/check": "git --version"},
                "repositoryChecks": [{
                    "name": "lint",
                    "kind": "lint",
                    "command": command,
                    "covers": ["rust/check"],
                }],
            })
            .to_string(),
        )
        .unwrap();
        crate::support::commit_config(&s.top);
        write(&s, "tests/new.rs", "#[test]\nfn missing() {}\n");
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::test_first(&s.ctx()));
        assert_eq!(verdict, Verdict::Pass, "{name}");
        assert!(
            trace
                .commands
                .iter()
                .any(|command| command["id"] == "repository-lint"),
            "{name}: {:?}",
            trace.commands
        );
        let rust_ran = trace
            .commands
            .iter()
            .any(|command| command["id"] == "rust-check");
        assert_eq!(rust_ran, pack_runs, "{name}: {:?}", trace.commands);
    }
    // The covered pack check's `testFirst` allow and refuse lists judge the coverer's output.
    for (name, output, refuses) in [
        (
            "an allowed diagnostic passes the coverer",
            "error[E0425]: cannot find value `missing` in this scope\n --> tests/new.rs:3:5",
            false,
        ),
        (
            "a refused diagnostic in an allowed block refuses",
            "error[E0425]: undeclared crate\n --> tests/new.rs:3:5",
            true,
        ),
        (
            "a diagnostic outside the allow list refuses",
            "error[E0308]: mismatched types\n --> tests/new.rs:3:5",
            true,
        ),
    ] {
        let s = Scenario::new(
            &format!(
                "repository-test-first-judge-{}",
                name.replace([' ', '/'], "-")
            ),
            true,
            "test -f missing",
        );
        let (first, second) = output.split_once('\n').unwrap();
        s.script(&format!("printf '%s\\n' '{first}' '{second}'\nexit 1"));
        std::fs::write(
            s.top.join(".adlc/config.json"),
            json!({
                "test": {"command": "test -f missing"},
                "staticChecks": {"rust/check": "git --version"},
                "repositoryChecks": [{
                    "name": "lint",
                    "kind": "lint",
                    "command": "./check tests/new.rs",
                    "covers": ["rust/check"],
                }],
            })
            .to_string(),
        )
        .unwrap();
        crate::support::commit_config(&s.top);
        write(&s, "tests/new.rs", "#[test]\nfn missing() {}\n");
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::test_first(&s.ctx()));
        assert!(
            trace
                .commands
                .iter()
                .any(|command| command["id"] == "repository-lint"),
            "{name}: {:?}",
            trace.commands
        );
        assert!(
            !trace
                .commands
                .iter()
                .any(|command| command["id"] == "rust-check"),
            "{name}: {:?}",
            trace.commands
        );
        match (refuses, verdict) {
            (false, Verdict::Pass) => {}
            (true, Verdict::NotReady { message, next }) => {
                assert!(
                    message.contains("Static check `repository/lint`")
                        && message.contains("./check tests/new.rs")
                        && message.contains(first),
                    "{name}: {message}"
                );
                assert!(next.contains("./check tests/new.rs"), "{name}: {next}");
            }
            (_, verdict) => panic!("{name}: expected refuses={refuses}, got {verdict:?}"),
        }
    }
}

/// A scenario whose base holds the check script, `files` and a repository check `owners`
/// with `paths` and `covers`. The language pack checks are replaced by a command that
/// passes.
fn scenario(
    name: &str,
    paths: Option<serde_json::Value>,
    covers: Option<serde_json::Value>,
    files: &[(&str, &str)],
) -> Scenario {
    let s = Scenario::new(
        &format!("repository-check-{}", name.replace(' ', "-")),
        false,
        "git --version",
    );
    let mut overrides = serde_json::Map::new();
    for pack in adlc_packs::manifest::builtin().unwrap() {
        for check in &pack.static_checks {
            if check.lint.is_none() {
                overrides.insert(format!("{}/{}", pack.id, check.id), json!("git --version"));
            }
        }
    }
    let mut check = json!({"name":"owners","command":"./check-owners"});
    if let Some(paths) = paths {
        check["paths"] = paths;
    }
    if let Some(covers) = covers {
        check["covers"] = covers;
    }
    let config = json!({
        "test":{"command":"git --version"},
        "staticChecks":overrides,
        "repositoryChecks":[check],
    });
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    crate::support::commit_config(&s.top);
    crate::evidence_repo::write_executable(&s.top.join("check-owners"), CHECK, 0o755);
    for (path, text) in files {
        write(&s, path, text);
    }
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    s
}

fn write(s: &Scenario, path: &str, text: &str) {
    let path = s.top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
