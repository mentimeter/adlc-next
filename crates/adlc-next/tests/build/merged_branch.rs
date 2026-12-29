//! Starting new work from a branch whose changes are already on origin.
use crate::support::{BIN, git, init_repo};
use adlc_conformance::model_stub::Stub;
use adlc_conformance::{
    core::{Serve, say},
    fixture::Scratch,
    test_env,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const REQUEST: &str = "Add a payment retry";
const TRACKING: &str = "refs/remotes/origin/main";

fn tool_available(tool: &str, mut command: Command) -> bool {
    match command.arg("--version").output() {
        Ok(output) => {
            assert!(output.status.success(), "{tool} --version failed");
            true
        }
        Err(error) if error.kind() == ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            say(&format!("skipped: install {tool} to test merged branches"));
            false
        }
        Err(error) => panic!("{tool} is required to test merged branches: {error}"),
    }
}

fn git_available() -> bool {
    tool_available("git", test_env::git())
}

struct Fixture {
    home: PathBuf,
    main: PathBuf,
    origin: PathBuf,
    _scratch: Scratch,
}

impl Fixture {
    fn new() -> Self {
        let scratch = adlc_conformance::target_scratch!("merged-branch");
        let home = adlc_conformance::test_paths::plain_canonical(&scratch);
        let main = home.join("main");
        let origin = home.join("origin.git");
        fs::create_dir(&main).unwrap();
        init_repo(&main);
        git(&main, &["checkout", "-b", "main"]);
        fs::create_dir(main.join(".adlc")).unwrap();
        commit_file(
            &main,
            ".adlc/config.json",
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
            "Configure the project",
        );
        git(
            &home,
            &["init", "--bare", "--initial-branch=main", "origin.git"],
        );
        git(
            &main,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&main, &["push", "origin", "main"]);
        git(&main, &["remote", "set-head", "origin", "main"]);
        git(&main, &["checkout", "-b", "topic"]);
        commit_file(&main, "invoices.txt", "Invoice export\n", "Export invoices");
        commit_file(&main, "columns.txt", "Amount\n", "List export columns");
        git(&main, &["push", "origin", "topic"]);
        Self {
            home,
            main,
            origin,
            _scratch: scratch,
        }
    }

    fn remote_checkout(&self) -> PathBuf {
        git(&self.home, &["clone", "origin.git", "publisher"]);
        self.home.join("publisher")
    }

    fn squash(publisher: &Path) {
        git(publisher, &["merge", "--squash", "origin/topic"]);
        git(publisher, &["commit", "-m", "Squash invoice export"]);
    }

    fn publish(publisher: &Path) -> String {
        git(publisher, &["push", "origin", "main"]);
        git(publisher, &["rev-parse", "HEAD"])
    }

    fn merged(&self, fetch: bool) -> String {
        let publisher = self.remote_checkout();
        Self::squash(&publisher);
        // A later change on main makes its tree different from the topic tree.
        commit_file(&publisher, "news.txt", "New release\n", "Announce release");
        let tip = Self::publish(&publisher);
        if fetch {
            git(&self.main, &["fetch", "origin"]);
        }
        tip
    }

    fn linked_topic(&self) -> PathBuf {
        git(&self.main, &["checkout", "main"]);
        let linked = self.home.join("linked");
        git(
            &self.main,
            &["worktree", "add", linked.to_str().unwrap(), "topic"],
        );
        linked
    }

    fn ask(&self, cwd: &Path, mode: &str, env: &[(&str, &str)], mut packet: Value) -> Value {
        let settings = self.home.join("settings.json");
        fs::write(&settings, json!({"worktree":{"mode":mode}}).to_string()).unwrap();
        let mut settings_env = vec![("ADLC_NEXT_SETTINGS", settings.to_str().unwrap())];
        settings_env.extend_from_slice(env);
        packet["id"] = json!("merged");
        packet["session"] = json!("merged-session");
        Serve::start_with_env(Path::new(BIN), cwd, &settings_env)
            .unwrap()
            .ask(&packet.to_string(), Duration::from_secs(65))
            .unwrap()
    }

    fn start(&self, cwd: &Path, mode: &str, env: &[(&str, &str)]) -> Value {
        self.ask(cwd, mode, env, json!({"op":"start","request":REQUEST}))
    }

    fn state_dir(&self) -> PathBuf {
        self.main.join(".git/adlc-next")
    }

    fn assert_no_run(&self, reply: &Value) {
        assert!(reply["run"].is_null(), "{reply}");
        let runs = self.state_dir().join("runs");
        match fs::read_dir(&runs) {
            Ok(mut entries) => assert!(entries.next().is_none(), "{runs:?} is not empty"),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => panic!("cannot read {runs:?}: {error}"),
        }
    }

    fn assert_handoff(&self, reply: &Value, tip: &str) {
        assert_eq!(reply["ok"], true, "{reply}");
        assert_no_questions(reply);
        self.assert_no_run(reply);
        assert!(reply["retroactive"].is_null(), "{reply}");
        assert!(reply["worktree"]["branch"].is_null(), "{reply}");
        assert_eq!(reply["worktree"]["base"], tip, "{reply}");
        assert!(
            adlc::worktree::list(&self.main.join(".git"))
                .iter()
                .any(|tree| {
                    reply["worktree"]["path"] == json!(tree.path)
                        && git(&tree.path, &["rev-parse", "HEAD"]) == tip
                        && git(&tree.path, &["branch", "--show-current"]).is_empty()
                }),
            "expected a detached managed worktree at {tip}: {reply}"
        );
    }
}

fn commit_file(repo: &Path, name: &str, contents: &str, message: &str) {
    fs::write(repo.join(name), contents).unwrap();
    git(repo, &["add", "--", name]);
    git(repo, &["commit", "-m", message]);
}

fn assert_no_questions(reply: &Value) {
    assert!(
        reply["questions"].is_null() || reply["questions"] == json!([]),
        "{reply}"
    );
}

#[test]
fn a_merged_branch_request_hands_off_as_new_work() {
    if !git_available() || !tool_available("curl", Command::new("curl")) {
        return;
    }
    let f = Fixture::new();
    let tip = f.merged(true);
    let head = git(&f.main, &["rev-parse", "HEAD"]);
    let judge = Stub::start(vec![]);
    let key = ["synthetic", "judge", &std::process::id().to_string()].join("-");
    let reply = f.start(
        &f.main,
        "reuse",
        &[
            ("ADLC_JUDGE_URL", &judge.url()),
            ("ADLC_JUDGE_API_KEY", &key),
        ],
    );
    assert!(
        judge.requests().is_empty(),
        "merged work does not call the relation judge"
    );
    f.assert_handoff(&reply, &tip);
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("session.move"), "{reply}");
    // The message for the new session starts with the request, then the setup lines, then the
    // call line.
    let (_, message) = text.split_once("\nMessage:\n\n").expect("a Message: line");
    let (first, tail) = message.split_once("\n\n---\n").expect("a --- line");
    assert_eq!(first, REQUEST, "{reply}");
    assert!(
        tail.starts_with("If HEAD is detached")
            && tail.ends_with("Call adlc_next with action start. The request is all the text above the last line ---, word for word."),
        "{reply}"
    );
    assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&f.main, &["branch", "--show-current"]), "topic");
    let status = f.ask(&f.main, "reuse", &[], json!({"op":"status"}));
    assert_ne!(
        status["refusal"]["code"], "retroactive-choice-pending",
        "{status}"
    );

    // New work on a dirty merged branch still hands off, and the checkout keeps its files. A
    // request about this branch meets the clean-tree check.
    let dirty = f.main.join("draft.txt");
    fs::write(&dirty, "Uncommitted draft\n").unwrap();
    let reply = f.start(&f.main, "reuse", &[]);
    f.assert_handoff(&reply, &tip);
    assert_eq!(fs::read_to_string(&dirty).unwrap(), "Uncommitted draft\n");
    assert_eq!(git(&f.main, &["branch", "--show-current"]), "topic");
    let reply = f.ask(
        &f.main,
        "reuse",
        &[],
        json!({"op":"start","request":"continue this branch"}),
    );
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    f.assert_no_run(&reply);
}

#[test]
fn a_merged_branch_is_found_behind_a_stale_local_ref() {
    if !git_available() {
        return;
    }
    for method in ["squash", "merge", "rebase"] {
        let f = Fixture::new();
        let before = git(&f.main, &["show-ref"]);
        let publisher = f.remote_checkout();
        commit_file(&publisher, "news.txt", "New release\n", "Announce release");
        match method {
            "squash" => Fixture::squash(&publisher),
            "merge" => {
                git(&publisher, &["merge", "--no-ff", "origin/topic"]);
            }
            "rebase" => {
                git(&publisher, &["cherry-pick", "origin/topic~2..origin/topic"]);
            }
            _ => unreachable!(),
        }
        let tip = Fixture::publish(&publisher);
        let reply = f.start(&f.main, "reuse", &[]);
        f.assert_handoff(&reply, &tip);
        assert_eq!(
            git(&f.main, &["show-ref"]),
            before,
            "{method}: start moved a local ref"
        );
    }
}

#[test]
fn a_merged_branch_without_a_request_hands_off_and_asks_for_one() {
    if !git_available() {
        return;
    }
    let f = Fixture::new();
    let tip = f.merged(true);
    let reply = f.ask(&f.main, "reuse", &[], json!({"op":"start"}));
    f.assert_handoff(&reply, &tip);
    assert!(reply["request"].is_null(), "{reply}");
    let text = reply["text"].as_str().unwrap().to_lowercase();
    assert!(
        text.contains("session.move") && text.contains("ask the owner") && text.contains("request"),
        "{reply}"
    );
    assert!(
        !text.contains("action start"),
        "do not start without the next request: {reply}"
    );
}

#[test]
fn a_merged_branch_with_later_commits_keeps_retroactive() {
    if !git_available() {
        return;
    }
    for case in ["unmerged", "later commit", "reverted", "conflict"] {
        let f = Fixture::new();
        let publisher = f.remote_checkout();
        match case {
            "unmerged" => {}
            "later commit" => {
                Fixture::squash(&publisher);
                commit_file(&f.main, "notes.txt", "After the merge\n", "Add notes");
            }
            "reverted" => {
                Fixture::squash(&publisher);
                Fixture::publish(&publisher);
                // The local ref still looks merged after origin reverts the squash.
                git(&f.main, &["fetch", "origin"]);
                git(&publisher, &["revert", "--no-edit", "HEAD"]);
            }
            "conflict" => {
                commit_file(
                    &publisher,
                    "invoices.txt",
                    "Other export\n",
                    "Add another export",
                );
            }
            _ => unreachable!(),
        }
        Fixture::publish(&publisher);
        if case != "reverted" {
            git(&f.main, &["fetch", "origin"]);
        }
        let reply = f.start(&f.main, "reuse", &[]);
        assert_eq!(reply["ok"], true, "{case}: {reply}");
        assert_eq!(
            reply["questions"][0]["options"],
            json!(["These commits", "New work"]),
            "{case}: {reply}"
        );
        assert_eq!(
            reply["retroactive"]["head"],
            git(&f.main, &["rev-parse", "HEAD"]),
            "{case}: {reply}"
        );
        assert!(reply["worktree"].is_null(), "{case}: {reply}");
        f.assert_no_run(&reply);
    }
}

#[test]
fn a_merged_branch_hands_off_in_every_mode() {
    if !git_available() {
        return;
    }
    for (mode, linked) in [
        ("off", false),
        ("ask", false),
        ("reuse", true),
        ("new", false),
    ] {
        let f = Fixture::new();
        let tip = f.merged(true);
        let cwd = if linked {
            f.linked_topic()
        } else {
            f.main.clone()
        };
        let reply = f.start(&cwd, mode, &[]);
        f.assert_handoff(&reply, &tip);
        assert_eq!(
            reply["worktree"]["path"],
            json!(f.home.join("main.worktrees").join("1")),
            "{mode}, linked={linked}: {reply}"
        );
    }
}

#[test]
fn a_merged_branch_in_openchamber_moves_from_a_linked_worktree() {
    if !git_available() {
        return;
    }
    let f = Fixture::new();
    let tip = f.merged(true);
    let linked = f.linked_topic();
    let reply = f.start(&linked, "reuse", &[("OPENCHAMBER_RUNTIME", "desktop")]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_no_questions(&reply);
    f.assert_no_run(&reply);
    assert_eq!(reply["worktree"]["base"], tip, "{reply}");
    assert_eq!(
        reply["worktree"]["move"],
        json!({"tool":"session.moveToWorktree","worktree":"add-a-payment-retry","startRef":"origin/main","existingBranch":null,"carry":[],"undo":null}),
        "{reply}"
    );
    assert!(reply["worktree"]["path"].is_null(), "{reply}");
    assert_eq!(git(&linked, &["branch", "--show-current"]), "topic");
}

#[test]
fn a_merged_branch_command_skips_both_questions() {
    if !git_available() {
        return;
    }
    for mode in ["reuse", "ask"] {
        let f = Fixture::new();
        let tip = f.merged(true);
        let reply = f.ask(
            &f.main,
            mode,
            &[],
            json!({"op":"command","arguments":REQUEST}),
        );
        f.assert_handoff(&reply, &tip);
        assert!(
            reply["request"].is_null(),
            "the command does not start here: {reply}"
        );
    }
}

#[test]
fn a_merged_branch_without_a_worktree_runs_here_as_new_work() {
    if !git_available() {
        return;
    }
    for eval in [true, false] {
        let f = Fixture::new();
        f.merged(true);
        let config = f.home.join("eval").join("config.json");
        let eval_env = [("ADLC_NEXT_EVAL", config.to_str().unwrap())];
        let env = if eval {
            fs::create_dir(config.parent().unwrap()).unwrap();
            fs::write(
                &config,
                r#"{"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}"#,
            )
            .unwrap();
            &eval_env[..]
        } else {
            fs::write(f.home.join("main.worktrees"), "Block the worktree folder\n").unwrap();
            &[]
        };
        let reply = f.start(&f.main, "reuse", env);
        assert_eq!(reply["ok"], true, "eval={eval}: {reply}");
        assert_eq!(reply["step"], "plan", "eval={eval}: {reply}");
        assert_no_questions(&reply);
        assert!(reply["worktree"].is_null(), "{reply}");
        let run = reply["run"].as_str().expect("start creates a run");
        let state: Value = serde_json::from_slice(
            &fs::read(f.state_dir().join("runs").join(run).join("state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["request"], REQUEST, "{state}");
        assert_eq!(state["branch"], "topic", "{state}");
        assert_eq!(state["eval"].as_bool().unwrap_or(false), eval, "{state}");
        assert!(state["retroactive"].is_null(), "{state}");
    }
}

#[test]
fn a_merged_branch_fetch_failure_uses_the_local_ref() {
    if !git_available() {
        return;
    }
    for empty_origin in [false, true] {
        let f = Fixture::new();
        let tip = f.merged(true);
        fs::rename(&f.origin, f.home.join("old-origin.git")).unwrap();
        if empty_origin {
            git(
                &f.home,
                &["init", "--bare", "--initial-branch=main", "origin.git"],
            );
        }
        let reply = f.start(&f.main, "reuse", &[]);
        f.assert_handoff(&reply, &tip);
        assert_eq!(git(&f.main, &["rev-parse", TRACKING]), tip);
        assert!(
            reply["notice"].is_null(),
            "the merged check adds no notice: {reply}"
        );
    }
}

const DETACHED: &str = "If HEAD is detached";
const FETCH: &str = "Run `git fetch origin` in the new worktree";

#[test]
fn a_merged_branch_hand_off_fetches_only_when_the_tracking_ref_is_stale() {
    if !git_available() {
        return;
    }
    for fetched in [false, true] {
        let f = Fixture::new();
        let tip = f.merged(fetched);
        let reply = f.start(&f.main, "reuse", &[]);
        f.assert_handoff(&reply, &tip);
        let text = reply["text"].as_str().unwrap();
        let open = reply["worktree"]["command"].as_str().expect("a command");
        for (name, words) in [("text", text), ("command", open)] {
            assert!(
                words.contains(DETACHED),
                "fetched={fetched} {name}: {reply}"
            );
            assert_eq!(
                words.contains(FETCH),
                !fetched,
                "fetched={fetched} {name}: {reply}"
            );
        }
    }
}

#[test]
fn a_merged_branch_hand_off_without_a_request_has_no_message_line() {
    if !git_available() {
        return;
    }
    for fetched in [false, true] {
        let f = Fixture::new();
        let tip = f.merged(fetched);
        let reply = f.ask(&f.main, "reuse", &[], json!({"op":"start"}));
        f.assert_handoff(&reply, &tip);
        let text = reply["text"].as_str().unwrap();
        assert!(!text.contains("Message:"), "fetched={fetched}: {reply}");
        assert!(text.contains(DETACHED), "fetched={fetched}: {reply}");
        assert_eq!(text.contains(FETCH), !fetched, "fetched={fetched}: {reply}");
    }
}

#[test]
fn a_merged_branch_in_openchamber_fetches_only_when_the_tracking_ref_is_stale() {
    if !git_available() {
        return;
    }
    for fetched in [false, true] {
        let f = Fixture::new();
        f.merged(fetched);
        let linked = f.linked_topic();
        let reply = f.start(&linked, "reuse", &[("OPENCHAMBER_RUNTIME", "desktop")]);
        assert_eq!(reply["ok"], true, "{reply}");
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains("\nMessage:\n\n"),
            "fetched={fetched}: {reply}"
        );
        assert_eq!(text.contains(FETCH), !fetched, "fetched={fetched}: {reply}");
        assert!(!text.contains(DETACHED), "fetched={fetched}: {reply}");
    }
}
