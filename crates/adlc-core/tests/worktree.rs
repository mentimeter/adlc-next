//! New work in its own worktree: the decision, create, reuse and the hand-off reply.
mod support;
use adlc_core::settings::WorktreeMode;
use adlc_core::worktree::{self, Decision, Here, MARKER};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::{BIN, init_repo};

const NOW: u64 = 2_000_000_000;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A main checkout on `main` with a bare origin. Worktrees go beside it, inside the scratch.
struct Fixture {
    _scratch: adlc_conformance::fixture::Scratch,
    main: PathBuf,
    origin: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let scratch = adlc_conformance::target_scratch!(label);
        let main = scratch.join("main");
        let origin = scratch.join("origin.git");
        std::fs::create_dir_all(&main).unwrap();
        // The core reports canonical paths, for example /private/var on macOS.
        let main = main.canonicalize().unwrap();
        init_repo(&main);
        git(&main, &["checkout", "--quiet", "-b", "main"]);
        std::fs::write(main.join("README.md"), "Synthetic project\n").unwrap();
        git(&main, &["add", "README.md"]);
        git(&main, &["commit", "--quiet", "-m", "Start"]);
        git(
            &scratch,
            &["init", "--quiet", "--bare", origin.to_str().unwrap()],
        );
        git(
            &main,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&main, &["push", "--quiet", "origin", "main"]);
        git(&main, &["fetch", "--quiet", "origin"]);
        git(&main, &["remote", "set-head", "origin", "main"]);
        Self {
            _scratch: scratch,
            main,
            origin,
        }
    }

    fn common(&self) -> PathBuf {
        self.main.join(".git")
    }

    fn slot(&self, n: u32) -> PathBuf {
        self.main
            .with_file_name("main.worktrees")
            .join(n.to_string())
    }

    /// Adds a commit to origin's main from a second clone.
    fn advance_origin(&self) -> String {
        let other = self.main.with_file_name("other");
        git(
            self.main.parent().unwrap(),
            &[
                "clone",
                "--quiet",
                "--branch",
                "main",
                self.origin.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        init_repo(&other);
        std::fs::write(other.join("NEWS.md"), "Later\n").unwrap();
        git(&other, &["add", "NEWS.md"]);
        git(&other, &["commit", "--quiet", "-m", "Later"]);
        git(&other, &["push", "--quiet", "origin", "HEAD:main"]);
        git(&other, &["rev-parse", "HEAD"])
    }

    fn decide(&self, mode: WorktreeMode, now: u64) -> Decision {
        worktree::decide(&self.main, mode, now)
    }

    fn hand_off(&self, mode: WorktreeMode, now: u64) -> worktree::HandOff {
        match self.decide(mode, now) {
            Decision::HandOff(hand_off) => hand_off,
            other => panic!("expected a hand-off, got {other:?}"),
        }
    }
}

/// Moves a hand-off's claim into the past, as if its hold had ended.
fn expire(path: &Path) {
    let admin = PathBuf::from(git(path, &["rev-parse", "--absolute-git-dir"]));
    let marker: Value =
        serde_json::from_str(&std::fs::read_to_string(admin.join(MARKER)).unwrap()).unwrap();
    std::fs::write(
        admin.join(MARKER),
        json!({"claimed":0,"base":marker["base"]}).to_string(),
    )
    .unwrap();
}

#[test]
fn new_work_from_a_dirty_main_checkout_gets_a_worktree_from_the_latest_origin() {
    let f = Fixture::new("worktree-create");
    std::fs::write(f.main.join("notes.txt"), "the owner's own work\n").unwrap();
    std::fs::write(f.main.join("README.md"), "edited by the owner\n").unwrap();
    let latest = f.advance_origin();
    let hand_off = f.hand_off(WorktreeMode::Reuse, NOW);
    assert_eq!(hand_off.path, f.slot(1));
    assert!(!hand_off.reused);
    assert_eq!(hand_off.branch, "main");
    assert_eq!(
        hand_off.base, latest,
        "the core fetches origin's default branch"
    );
    assert_eq!(hand_off.notice, None);
    assert_eq!(git(&hand_off.path, &["rev-parse", "HEAD"]), latest);
    assert!(hand_off.path.join("NEWS.md").is_file());
    assert_eq!(git(&hand_off.path, &["status", "--porcelain"]), "");
    // The owner's checkout and its changes stay as they were.
    assert_eq!(
        std::fs::read_to_string(f.main.join("notes.txt")).unwrap(),
        "the owner's own work\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.main.join("README.md")).unwrap(),
        "edited by the owner\n"
    );
    assert_eq!(git(&f.main, &["branch", "--show-current"]), "main");
    assert_eq!(worktree::list(&f.common()).len(), 1);
}

#[test]
fn a_held_worktree_is_not_handed_out_twice_and_an_expired_hold_is_reused() {
    let f = Fixture::new("worktree-hold");
    let first = f.hand_off(WorktreeMode::Reuse, NOW);
    let second = f.hand_off(WorktreeMode::Reuse, NOW + 60);
    assert_eq!(
        (first.path.clone(), second.path.clone()),
        (f.slot(1), f.slot(2))
    );
    // A run that has not started yet keeps the worktree busy until the hold ends.
    let later = NOW + worktree::HOLD.as_secs() + 1;
    let third = f.hand_off(WorktreeMode::Reuse, later);
    assert_eq!(third.path, f.slot(1));
    assert!(third.reused);
    // `new` never reuses.
    expire(&f.slot(2));
    let fresh = f.hand_off(WorktreeMode::New, later);
    assert_eq!(fresh.path, f.slot(3));
    assert!(!fresh.reused);
}

#[test]
fn reuse_never_takes_dirty_or_unpushed_work_and_keeps_it() {
    let f = Fixture::new("worktree-busy");
    let dirty = f.hand_off(WorktreeMode::Reuse, NOW).path;
    let unpushed = f.hand_off(WorktreeMode::Reuse, NOW).path;
    let finished = f.hand_off(WorktreeMode::Reuse, NOW).path;
    for path in [&dirty, &unpushed, &finished] {
        expire(path);
    }
    std::fs::write(dirty.join("draft.txt"), "keep me\n").unwrap();
    git(&unpushed, &["checkout", "--quiet", "-b", "feature"]);
    std::fs::write(unpushed.join("feature.txt"), "local only\n").unwrap();
    git(&unpushed, &["add", "feature.txt"]);
    git(&unpushed, &["commit", "--quiet", "-m", "Local only"]);
    // A finished run: its branch is on origin and its tree is clean.
    git(&finished, &["checkout", "--quiet", "-b", "done"]);
    std::fs::write(finished.join("done.txt"), "merged\n").unwrap();
    git(&finished, &["add", "done.txt"]);
    git(&finished, &["commit", "--quiet", "-m", "Done"]);
    git(&finished, &["push", "--quiet", "origin", "done"]);
    let line = worktree::doctor_line(&f.common(), NOW);
    assert!(
        line.starts_with("worktrees: 3 made by adlc-next, ")
            && line.contains(&format!("idle: {}.", finished.display())),
        "{line}"
    );
    let reused = f.hand_off(WorktreeMode::Reuse, NOW);
    assert_eq!(reused.path, finished);
    assert!(reused.reused);
    assert_eq!(git(&finished, &["rev-parse", "HEAD"]), reused.base);
    assert_eq!(
        git(&finished, &["rev-parse", "done"]),
        git(&f.origin, &["rev-parse", "done"])
    );
    assert_eq!(
        std::fs::read_to_string(dirty.join("draft.txt")).unwrap(),
        "keep me\n"
    );
    assert_eq!(git(&unpushed, &["branch", "--show-current"]), "feature");
    assert_eq!(f.hand_off(WorktreeMode::Reuse, NOW).path, f.slot(4));
}

#[test]
fn the_request_runs_here_where_no_worktree_applies() {
    let f = Fixture::new("worktree-here");
    assert_eq!(
        f.decide(WorktreeMode::Off, NOW),
        Decision::Here(Here::Off, None)
    );
    assert_eq!(
        f.decide(WorktreeMode::Ask, NOW),
        Decision::Here(Here::Ask, None)
    );
    let linked = f.hand_off(WorktreeMode::Reuse, NOW).path;
    assert_eq!(
        worktree::decide(&linked, WorktreeMode::Reuse, NOW),
        Decision::Here(Here::LinkedWorktree, None)
    );
    git(&f.main, &["checkout", "--quiet", "-b", "topic"]);
    assert_eq!(
        f.decide(WorktreeMode::Reuse, NOW),
        Decision::Here(Here::OtherBranch, None)
    );
    git(&f.main, &["checkout", "--quiet", "--detach"]);
    assert_eq!(
        f.decide(WorktreeMode::Reuse, NOW),
        Decision::Here(Here::OtherBranch, None)
    );
    let plain = adlc_conformance::target_scratch!("worktree-no-origin");
    support::init_repo(&plain);
    assert_eq!(
        worktree::decide(&plain, WorktreeMode::Reuse, NOW),
        Decision::Here(Here::NoOrigin, None)
    );
    assert_eq!(worktree::list(&f.common()).len(), 1);
}

fn command(cwd: &Path, settings: &Path, arguments: &str) -> Value {
    let mut child = Command::new(BIN)
        .arg("serve")
        .current_dir(cwd)
        .env("ADLC_NEXT_SETTINGS", settings)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"id":"c-1","session":"s-1","op":"command","arguments":arguments});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{request}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let line = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str(line.lines().next().unwrap_or_default())
        .unwrap_or_else(|error| panic!("{error}: {line}{}", String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_command_reply_hands_the_request_to_the_worktree() {
    let f = Fixture::new("worktree-command");
    let settings = f.main.parent().unwrap().join("settings.json");
    let request = "Add CSV export\nKeep the owner's columns.";
    let reply = command(&f.main, &settings, request);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("request").is_none(), "no start here: {reply}");
    let path = f.slot(1);
    assert_eq!(reply["worktree"]["path"], json!(path), "{reply}");
    assert_eq!(reply["worktree"]["reused"], false, "{reply}");
    let text = reply["text"].as_str().unwrap();
    let open = reply["worktree"]["command"].as_str().unwrap();
    assert!(
        text.contains("Do not call start here") && text.contains(open),
        "{text}"
    );
    if cfg!(unix) {
        assert!(
            open.ends_with("'/adlc-next Add CSV export\nKeep the owner'\\''s columns.'"),
            "{open}"
        );
    }
    std::fs::write(&settings, r#"{"worktree":{"mode":"off"}}"#).unwrap();
    let reply = command(&f.main, &settings, request);
    assert_eq!(reply["request"], request, "{reply}");
    assert!(reply.get("worktree").is_none(), "{reply}");
    // Resuming with no text never moves.
    std::fs::remove_file(&settings).unwrap();
    let reply = command(&f.main, &settings, "");
    assert!(reply.get("worktree").is_none(), "{reply}");
    assert_eq!(worktree::list(&f.common()).len(), 1);
}
