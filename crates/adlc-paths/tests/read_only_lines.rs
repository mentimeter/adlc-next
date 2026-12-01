//! Lines with substitutions, plain assignments and `for` loops pass when the
//! guard proves that they only read. Writers, redirects and reserved actions
//! inside them stay guarded.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

const EXAMPLE: &str = "ls .adlc/changes/ | head; f=$(ls -d .adlc/changes/*/spec.md | grep -v T-sample | head -3); for x in $f; do grep -n -A3 \"### Checks\" $x; done";

/// A repository root on disk with synthetic change folders.
fn repository() -> tempfile_dir::Dir {
    let dir = tempfile_dir::Dir::new("read-only-lines");
    for change in ["T-sample", "T-export", "T-import"] {
        let folder = dir.path().join(".adlc/changes").join(change);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("spec.md"),
            "# Spec\n\n### Checks\n\n- `cat a`\n",
        )
        .unwrap();
    }
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    dir
}

fn plan(root: &std::path::Path) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.to_string_lossy().into_owned(),
        step: "plan".into(),
        may_write: vec![".adlc/changes/T-export/**".into()],
        frozen: vec![],
        harness_owned: vec![],
    }
}

fn run(ctx: &StepContext, args: serde_json::Value) -> Decision {
    decide(ctx, "bash", &args)
}

#[test]
fn the_example_inspection_passes_at_plan() {
    let repo = repository();
    let ctx = plan(repo.path());
    assert_eq!(run(&ctx, json!({"command": EXAMPLE})), Decision::Allow);
    assert_eq!(
        run(&ctx, json!({"command": EXAMPLE, "workdir": "."})),
        Decision::Allow
    );
}

#[test]
fn proven_reads_need_the_repository_root() {
    let repo = repository();
    let ctx = plan(repo.path());
    assert!(matches!(
        run(&ctx, json!({"command": EXAMPLE, "workdir": "src"})),
        Decision::Deny { .. }
    ));
}

#[test]
fn nested_writers_and_redirects_stay_guarded() {
    let repo = repository();
    let ctx = plan(repo.path());
    for command in [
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
    ] {
        assert!(
            matches!(
                run(&ctx, json!({"command": command})),
                Decision::Deny { .. }
            ),
            "allowed {command}"
        );
    }
}

#[test]
fn reserved_actions_inside_substitutions_stay_denied() {
    let repo = repository();
    let ctx = plan(repo.path());
    for command in [
        "f=$(adlc-next approve)",
        "for x in $(ls); do adlc-next stop; done",
    ] {
        match run(&ctx, json!({"command": command})) {
            Decision::Deny { .. } => {}
            Decision::Allow => panic!("allowed {command}"),
        }
    }
}

/// A small temporary folder that removes itself, so the test needs no new
/// dependency.
mod tempfile_dir {
    use std::path::{Path, PathBuf};

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new(name: &str) -> Dir {
            let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
                "{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Dir(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
