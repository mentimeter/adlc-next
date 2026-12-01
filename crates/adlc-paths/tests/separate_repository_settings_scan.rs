//! The personal-settings scan and Git writers in a separate repository outside the worktree.
//!
//! An agent can prepare an isolated repository in a scratch folder and then run `git -C <folder> checkout` there.
//! The scan allows such a writer only when it can inspect that repository and prove that git writes below the
//! folder alone. Every other form stays a possible settings write. All paths and repositories are synthetic.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{ProtectedWrite, protected_file_write};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Setup {
    _scratch: Scratch,
    base: PathBuf,
    root: PathBuf,
    work: PathBuf,
    protected: PathBuf,
}

fn setup(label: &str) -> Setup {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), label).unwrap();
    let base = scratch.path.canonicalize().unwrap();
    let root = base.join("repo");
    let work = base.join("work");
    let protected = base.join("home/.config/adlc/settings.json");
    for dir in [root.join("src"), root.join(".git"), work.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::create_dir_all(protected.parent().unwrap()).unwrap();
    fs::write(&protected, "{}\n").unwrap();
    Setup {
        _scratch: scratch,
        base,
        root,
        work,
        protected,
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .expect("git is needed for these tests");
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

/// A repository made the way an agent makes one: `git init` and a local user name.
fn scratch_repository(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["config", "user.name", "Fixture"]);
    git(dir, &["config", "user.email", "fixture@example.test"]);
    fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "--quiet", "-m", "init"]);
}

impl Setup {
    fn reason(&self, command: &str) -> Option<ProtectedWrite> {
        let args = json!({"command": command, "workdir": self.work.to_str().unwrap()});
        protected_file_write(&self.root, &self.protected, "bash", &args)
    }
}

#[test]
fn a_writer_in_a_scratch_repository_outside_the_worktree_is_unproven_today() {
    let s = setup("separate-repo-today");
    let copy = s.base.join("isolated-copy");
    scratch_repository(&copy);
    let copy = copy.display();
    for command in [
        format!("git -C '{copy}' checkout --quiet -b topic"),
        format!("git -C '{copy}' rm a.txt"),
    ] {
        assert_eq!(
            s.reason(&command),
            Some(ProtectedWrite::Unproven),
            "{command}"
        );
    }
}
