//! Repository checks at static checks and, for a format or lint check, at test-first, and static
//! checks that fail the same way on the run base (contract §11.1, "Repository checks", and §6,
//! "Static checks that failed on the base").
//!
//! The fixtures are synthetic: the check is a short script that fails when a file holds
//! the word `bad`.
use super::{Scenario, support};
use adlc_packs::steps::{self, Verdict};
use serde_json::json;

#[cfg_attr(not(unix), allow(dead_code))]
const CHECK: &str = "#!/bin/sh\nfor file in docs/owners.txt docs/extra.txt; do\n  if grep -q bad \"$file\" 2>/dev/null; then\n    echo \"error: $file names no owner\"\n    failed=1\n  fi\ndone\nexit \"${failed:-0}\"\n";

/// One row: the name, the `paths` of the check or `None`, the files at the run base, the
/// files that the change writes, whether the check runs, and the result: `pass`, `refuse`
/// (the builder fixes it) or `base` (the owner decides).
type Row = (
    &'static str,
    Option<serde_json::Value>,
    &'static [(&'static str, &'static str)],
    &'static [(&'static str, &'static str)],
    bool,
    &'static str,
);

#[cfg(unix)]
#[test]
fn repository_checks_run_for_matching_paths_and_base_failures_go_to_the_owner() {
    let rows: [Row; 6] = [
        (
            "matching paths run the check",
            Some(json!(["docs/**"])),
            &[("docs/owners.txt", "ok\n")],
            &[("docs/notes.md", "Synthetic notes.\n")],
            true,
            "pass",
        ),
        (
            "other paths skip the check",
            Some(json!(["docs/**"])),
            &[("docs/owners.txt", "bad\n")],
            &[("notes/plan.md", "Synthetic plan.\n")],
            false,
            "pass",
        ),
        (
            "no paths run the check for every change",
            None,
            &[("docs/owners.txt", "ok\n")],
            &[("notes/plan.md", "Synthetic plan.\n")],
            true,
            "pass",
        ),
        (
            "a failure only on the branch refuses",
            Some(json!(["docs/**"])),
            &[("docs/owners.txt", "ok\n")],
            &[("docs/owners.txt", "bad\n")],
            true,
            "refuse",
        ),
        (
            "a new failure beside an old one refuses",
            Some(json!(["docs/**"])),
            &[("docs/owners.txt", "bad\n")],
            &[("docs/extra.txt", "bad\n")],
            true,
            "refuse",
        ),
        (
            "the same failure on the base goes to the owner",
            Some(json!(["docs/**"])),
            &[("docs/owners.txt", "bad\n")],
            &[("docs/notes.md", "Synthetic notes.\n")],
            true,
            "base",
        ),
    ];
    for (name, paths, base, change, runs, expect) in rows {
        let s = scenario(name, paths, base);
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

#[cfg(unix)]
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
            "staticChecks":{"rust/format":"git --version","rust/clippy":"git --version"},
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
}

/// A scenario whose base holds the check script, `files` and a repository check `owners`
/// with `paths`. The language pack checks are replaced by a command that passes.
#[cfg_attr(not(unix), allow(dead_code))]
fn scenario(name: &str, paths: Option<serde_json::Value>, files: &[(&str, &str)]) -> Scenario {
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
    let config = json!({
        "test":{"command":"git --version"},
        "staticChecks":overrides,
        "repositoryChecks":[check],
    });
    std::fs::write(s.top.join(".adlc/config.json"), config.to_string()).unwrap();
    crate::support::commit_config(&s.top);
    #[cfg(unix)]
    crate::evidence_repo::write_executable(&s.top.join("check-owners"), CHECK, 0o755);
    for (path, text) in files {
        write(&s, path, text);
    }
    support::commit(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    s
}

#[cfg_attr(not(unix), allow(dead_code))]
fn write(s: &Scenario, path: &str, text: &str) {
    let path = s.top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
