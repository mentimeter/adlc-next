//! Contract 8, "Agent notes": the guard reads `harnessOwned` from the run's config, not
//! from the worktree, and the config reader refuses a pattern that is not a notes folder.

#[path = "../../adlc-review/tests/support/mod.rs"]
mod support;

use adlc_core::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use support::{Repo, git};

/// A run whose open step may write nothing, on a base whose config holds `config`.
fn run_on_base(config: Value) -> (Repo, Engine) {
    let repo = Repo::default();
    repo.write(".adlc/config.json", &config.to_string());
    git(&repo.top, &["add", ".adlc/config.json"]);
    git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Configure notes",
        ],
    );
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(
            ["notes-step", "plan"]
                .into_iter()
                .map(|id| Step {
                    id,
                    instruction: "Write nothing.",
                    may_write: &[],
                    why: "Synthetic step",
                    check: |_| Outcome::Pass,
                    dispatch: None,
                })
                .collect(),
        )
        .unwrap(),
    );
    let started = engine.handle(&json!({"op":"start","session":"owner","request":"Check notes"}));
    assert_eq!(started["ok"], true, "{started}");
    (repo, engine)
}

fn write(engine: &Engine, path: &str) -> Value {
    engine.handle(&json!({
        "op":"tool-before", "session":"owner", "harness":"opencode",
        "tool":"write", "args":{"filePath":path, "content":"x\n"}
    }))
}

#[test]
fn a_worktree_change_to_the_list_does_not_reach_the_guard() {
    let (repo, engine) = run_on_base(json!({"harnessOwned":[".harness/notes/**"]}));
    let notes = write(&engine, ".harness/notes/log.md");
    assert_eq!(notes["decision"], "allow", "{notes}");
    let source = write(&engine, "src/a.rs");
    assert_eq!(source["decision"], "deny", "{source}");

    // The worktree config now claims every path and a source folder.
    repo.write(
        ".adlc/config.json",
        &json!({"harnessOwned":["**", "src/**", ".harness/notes/**"]}).to_string(),
    );
    let source = write(&engine, "src/a.rs");
    assert_eq!(source["decision"], "deny", "{source}");
    let other = write(&engine, "lib/b.rs");
    assert_eq!(other["decision"], "deny", "{other}");
    let notes = write(&engine, ".harness/notes/log.md");
    assert_eq!(notes["decision"], "allow", "{notes}");
}

#[test]
fn a_base_list_with_a_match_all_pattern_holds_no_folders() {
    let (_repo, engine) = run_on_base(json!({"harnessOwned":[".harness/notes/**", "**"]}));
    for path in ["src/a.rs", "lib/b.rs", ".harness/notes/log.md"] {
        let reply = write(&engine, path);
        assert_eq!(reply["decision"], "deny", "{path}: {reply}");
    }
}
