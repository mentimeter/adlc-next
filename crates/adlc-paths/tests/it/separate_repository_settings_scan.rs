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
};

struct Setup {
    _scratch: Scratch,
    base: PathBuf,
    root: PathBuf,
    work: PathBuf,
    protected: PathBuf,
}

fn setup(label: &str) -> Setup {
    let scratch = adlc_conformance::target_scratch!(label);
    // Git for Windows refuses the `\\?\` form that canonicalize gives there.
    let base = adlc_conformance::test_paths::plain_canonical(&scratch.path);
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
    let status = adlc_conformance::test_env::git()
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

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn a_writer_in_a_plain_scratch_repository_outside_the_worktree_is_allowed() {
    let s = setup("separate-repo-allowed");
    let copy = s.base.join("isolated-copy");
    scratch_repository(&copy);
    let clone = s.base.join("isolated-clone");
    git(
        &s.base,
        &[
            "clone",
            "--quiet",
            "--local",
            copy.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    for dir in [&copy, &clone] {
        let dir = dir.display();
        for command in [
            format!("git -C '{dir}' checkout --quiet -b topic"),
            format!("git -C '{dir}' checkout --quiet --detach {SHA}"),
            format!("git -C '{dir}' checkout main"),
            format!("git -C '{dir}' rm a.txt"),
            format!("git -C '{dir}' restore a.txt"),
            format!("git -C '{dir}' mv a.txt b.txt"),
            format!("git -C '{dir}' checkout -b topic && git -C '{dir}' status --short"),
        ] {
            assert_eq!(s.reason(&command), None, "{command}");
        }
    }
    // A relative folder from the call's workdir is the same repository.
    assert_eq!(s.reason("git -C ../isolated-copy checkout -b topic"), None);
}

#[test]
fn a_repository_whose_worktree_holds_the_settings_file_is_a_named_write() {
    let s = setup("separate-repo-named");
    let config = s.protected.parent().unwrap().parent().unwrap();
    scratch_repository(config);
    for command in [
        format!("git -C '{}' checkout main", config.display()),
        format!("git -C '{}' rm adlc/settings.json", config.display()),
    ] {
        assert_eq!(s.reason(&command), Some(ProtectedWrite::Named), "{command}");
    }
}

#[test]
fn a_repository_the_scan_cannot_prove_stays_unproven() {
    let s = setup("separate-repo-unproven");
    let settings_folder = s.protected.parent().unwrap().display().to_string();
    let config_cases: [(&str, String); 7] = [
        (
            "core-worktree",
            format!("[core]\n\tworktree = {settings_folder}\n"),
        ),
        ("include", "[include]\n\tpath = elsewhere.cfg\n".into()),
        (
            "include-if",
            "[includeIf \"gitdir:/\"]\n\tpath = elsewhere.cfg\n".into(),
        ),
        ("filter", "[filter \"x\"]\n\tsmudge = some-program\n".into()),
        (
            "hooks-path",
            "[core]\n\thooksPath = hooks-elsewhere\n".into(),
        ),
        ("fsmonitor", "[core]\n\tfsmonitor = some-program\n".into()),
        (
            "worktree-config",
            "[extensions]\n\tworktreeConfig = true\n".into(),
        ),
    ];
    for (name, extra) in config_cases {
        let dir = s.base.join(format!("config-{name}"));
        scratch_repository(&dir);
        let path = dir.join(".git/config");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str(&extra);
        fs::write(&path, text).unwrap();
        let command = format!("git -C '{}' checkout -b topic", dir.display());
        assert_eq!(s.reason(&command), Some(ProtectedWrite::Unproven), "{name}");
    }
    // A continued value can hide the next line from a line-by-line reading.
    let dir = s.base.join("config-continued");
    scratch_repository(&dir);
    let path = dir.join(".git/config");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("[user]\n\tname = a \\\n");
    fs::write(&path, text).unwrap();
    assert_eq!(
        s.reason(&format!("git -C '{}' checkout -b topic", dir.display())),
        Some(ProtectedWrite::Unproven)
    );

    // A hook runs a program.
    let dir = s.base.join("hook");
    scratch_repository(&dir);
    fs::write(dir.join(".git/hooks/post-checkout"), "#!/bin/sh\n").unwrap();
    assert_eq!(
        s.reason(&format!("git -C '{}' checkout -b topic", dir.display())),
        Some(ProtectedWrite::Unproven)
    );

    // A `.git` file points to a repository the scan does not read.
    let main = s.base.join("main-for-link");
    scratch_repository(&main);
    let linked = s.base.join("linked");
    git(
        &main,
        &["worktree", "add", "--quiet", linked.to_str().unwrap()],
    );
    assert_eq!(
        s.reason(&format!("git -C '{}' checkout -b other", linked.display())),
        Some(ProtectedWrite::Unproven)
    );

    // A `.git` that is not a valid repository lets git search the parent folders.
    let broken = s.base.join("broken");
    scratch_repository(&broken);
    fs::write(broken.join(".git/HEAD"), "not a head\n").unwrap();
    assert_eq!(
        s.reason(&format!("git -C '{}' checkout -b topic", broken.display())),
        Some(ProtectedWrite::Unproven)
    );

    let copy = s.base.join("isolated-copy");
    scratch_repository(&copy);
    fs::create_dir_all(copy.join("sub")).unwrap();
    let copy = copy.display();
    for command in [
        // A subfolder: the worktree is its parent, which the scan did not name.
        format!("git -C '{copy}/sub' checkout -b topic"),
        // A missing folder or one made earlier in the same line.
        format!("git -C '{}/missing' checkout -b topic", s.base.display()),
        format!(
            "git clone --quiet --local '{copy}' isolated-two && git -C isolated-two checkout --quiet --detach {SHA}"
        ),
        "git -C \"$COPY\" checkout -b topic".to_string(),
        // An earlier command could change the repository before the writer runs.
        format!(
            "git -C '{copy}' config core.worktree '{settings_folder}' && git -C '{copy}' checkout main"
        ),
        format!("true && git -C '{copy}' checkout -b topic"),
        format!("cd '{copy}' && git -C . checkout -b topic"),
        format!("git -C '{copy}' checkout -b topic | cat"),
        // Git environment assignments can move the worktree.
        format!("GIT_WORK_TREE='{settings_folder}' git -C '{copy}' checkout main"),
        format!("env GIT_WORK_TREE='{settings_folder}' git -C '{copy}' checkout main"),
        // Another -C step through a folder the scan cannot prove.
        format!(
            "git -C '{}' -C isolated-copy checkout -b topic",
            s.base.display()
        ),
    ] {
        assert_eq!(
            s.reason(&command),
            Some(ProtectedWrite::Unproven),
            "{command}"
        );
    }
    // A direct write beside the writer is still named.
    assert_eq!(
        s.reason(&format!(
            "git -C '{copy}' checkout -b topic && echo x > '{}'",
            s.protected.display()
        )),
        Some(ProtectedWrite::Named)
    );
}
