//! Repository checks at static checks, and static checks that fail the same way on the run
//! base (contract §11.1, "Repository checks", and §6, "Static checks that failed on the
//! base").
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
