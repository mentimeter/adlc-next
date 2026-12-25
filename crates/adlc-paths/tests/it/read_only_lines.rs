//! Lines with substitutions, plain assignments and `for` loops pass when the
//! guard proves that they only read. Writers, redirects and reserved actions
//! inside them stay guarded.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

const EXAMPLE: &str = "ls .adlc/changes/ | head; f=$(ls -d .adlc/changes/*/spec.md | grep -v T-sample | head -3); for x in $f; do grep -n -A3 \"### Checks\" $x; done";

/// A repository root on disk with synthetic change folders.
fn repository() -> Scratch {
    let dir = adlc_conformance::target_scratch!("read-only-lines");
    for change in ["T-sample", "T-export", "T-import"] {
        let folder = dir.join(".adlc/changes").join(change);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("spec.md"),
            "# Spec\n\n### Checks\n\n- `cat a`\n",
        )
        .unwrap();
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    dir
}

fn plan(root: &std::path::Path) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.to_string_lossy().into_owned(),
        step: "plan".into(),
        may_write: vec![".adlc/changes/T-export/**".into()],
        protected: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn mutation(root: &std::path::Path) -> StepContext {
    let mut ctx = plan(root);
    ctx.step = "mutation".into();
    ctx.may_write = vec![
        "tests/**".into(),
        ".adlc/changes/T-export/mutation.json".into(),
    ];
    ctx.protected = vec!["tests/existing.rs".into()];
    ctx
}

fn run(ctx: &StepContext, args: serde_json::Value) -> Decision {
    decide(ctx, "bash", &args)
}

#[test]
fn the_example_inspection_passes_at_plan() {
    let repo = repository();
    let ctx = plan(&repo);
    assert_eq!(run(&ctx, json!({"command": EXAMPLE})), Decision::Allow);
    assert_eq!(
        run(&ctx, json!({"command": EXAMPLE, "workdir": "."})),
        Decision::Allow
    );
    let mutation = mutation(&repo);
    for command in [
        "echo \"$(pwd)\"",
        "cat \"$(printf '%s' \"$(pwd)\")/Cargo.toml\"",
        "echo \"$(git status --short)\"",
    ] {
        assert_eq!(
            run(&mutation, json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn proven_reads_run_from_a_folder_below_the_root() {
    let repo = repository();
    let ctx = plan(&repo);
    assert_eq!(
        run(&ctx, json!({"command": EXAMPLE, "workdir": "src"})),
        Decision::Allow
    );
}

#[test]
fn nested_writers_and_redirects_stay_guarded() {
    let repo = repository();
    let commands = [
        "f=$(ls .adlc/changes); for x in $f; do rm -rf $x; done",
        "f=$(ls > .adlc/changes/T-export/list.txt)",
        "f=$(ls >> src/list.txt)",
        "for x in $(ls src); do cat $x; done > src/all.txt",
        "echo \"$(cat .adlc/changes/T-export/spec.md)\" >&src/out.txt",
        "for x in $(ls); do cp $x src; done",
        "p=$(echo rm); $p -rf src",
        "PATH=$(pwd)/src; ls",
        "x=$(ls) git status",
        "echo $(sed -i s/a/b/ src/a.rs)",
        "echo $(sh -c 'rm -rf src')",
        "ls $(ls | xargs rm)",
        "echo \"$(unknown-reader src)\"",
        "echo \"$(printf x > src/list.txt)\"",
        "echo \"$(printf x >> src/list.txt)\"",
    ];
    for step in ["plan", "mutation"] {
        let ctx = if step == "plan" {
            plan(&repo)
        } else {
            mutation(&repo)
        };
        for command in commands {
            assert!(
                matches!(
                    run(&ctx, json!({"command": command})),
                    Decision::Deny { .. }
                ),
                "allowed {command} in {step}"
            );
        }
    }
}

#[test]
fn reserved_actions_inside_substitutions_stay_denied() {
    let repo = repository();
    let ctx = plan(&repo);
    for command in [
        "f=$(adlc-next approve)",
        "for x in $(ls); do adlc-next stop; done",
    ] {
        match run(&ctx, json!({"command": command})) {
            Decision::Deny { .. } => {}
            Decision::Allow | Decision::AllowWithWarning { .. } => panic!("allowed {command}"),
        }
    }
}
