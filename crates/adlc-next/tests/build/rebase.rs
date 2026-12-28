//! `rebase` moves an open run with no commits past its base onto the newest commit of
//! origin's default branch (contract 7.2, "Move a run onto a newer base: `rebase`").

use crate::fixture;

use adlc::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use fixture::{Repo, git};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const SESSION: &str = "rebase-test";

fn call(engine: &Engine, op: &str) -> Value {
    {
        engine.handle(&json!({
            "session": SESSION, "op": op, "request": "Fix the export bug so that rows keep their order"
        }))
    }
}

struct Run {
    repo: Repo,
    remote: PathBuf,
    engine: Engine,
    run: String,
    base: String,
}

impl Run {
    fn dir(&self) -> PathBuf {
        self.repo.0.join(".git/adlc-next/runs").join(&self.run)
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir().join("state.json")).unwrap()).unwrap()
    }

    fn edit_state(&self, edit: impl FnOnce(&mut Value)) {
        let mut state = self.state();
        edit(&mut state);
        std::fs::write(self.dir().join("state.json"), state.to_string()).unwrap();
    }

    fn head(&self) -> String {
        git(&self.repo.0, &["rev-parse", "HEAD"])
    }

    fn tracking(&self) -> String {
        git(&self.repo.0, &["rev-parse", "refs/remotes/origin/main"])
    }

    fn rebase(&self) -> Value {
        call(&self.engine, "rebase")
    }
}

/// The newer base's config: the request names `export`, which it marks as sensitive code.
const CONFIG: &str =
    r#"{"signing":{"mode":"unsigned"},"signals":{"sensitive-code":{"paths":["export"]}}}"#;

/// A run at `plan` on branch `try`, started on the tip of origin's `main`.
fn planning_run() -> Run {
    planning_run_with(adlc::steps::signals_fixture())
}

fn planning_run_with(table: StepTable) -> Run {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", r#"{"signing":{"mode":"unsigned"}}"#);
    let remote = repo.bare();
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&repo.0, &["fetch", "--quiet", "origin"]);
    git(&repo.0, &["switch", "--quiet", "-c", "try"]);
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    let engine = Engine::new(repo.0.clone(), table);
    let started = call(&engine, "start");
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    Run {
        repo,
        remote,
        engine,
        run,
        base,
    }
}

/// Adds commits to origin's `main` from a second clone, as a merged pull request would.
/// The local tracking ref stays where it was. Returns the new tip.
fn advance_origin(remote: &Path, files: &[(&str, &str)]) -> String {
    let other = remote.with_file_name(format!(
        "other-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    git(
        remote,
        &[
            "clone",
            "--quiet",
            remote.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    for (key, value) in [
        ("user.name", "Other Author"),
        ("user.email", "other@example.org"),
        ("commit.gpgsign", "false"),
    ] {
        git(&other, &["config", key, value]);
    }
    for (file, text) in files {
        let path = other.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        git(&other, &["add", "--", file]);
        git(
            &other,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "merged change"],
        );
    }
    git(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    let tip = git(&other, &["rev-parse", "HEAD"]);
    std::fs::remove_dir_all(&other).unwrap();
    tip
}

fn refusal(reply: &Value) -> &str {
    reply["refusal"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"))
}

#[test]
fn a_run_at_plan_moves_onto_the_newest_default_branch() {
    let r = planning_run();
    let tip = advance_origin(
        &r.remote,
        &[
            ("merged.md", "Merged\n"),
            (".adlc/changes/T-OTHER/ticket.json", "{}\n"),
            // A living spec is documentation: its change does not refuse the move.
            (".adlc/specs/auth.md", "# Auth\n"),
        ],
    );
    // An uncommitted plan file in the run folder survives the move.
    let spec = r.repo.0.join(format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&r.run, None)
    ));
    std::fs::create_dir_all(spec.parent().unwrap()).unwrap();
    std::fs::write(&spec, "# Draft\n").unwrap();
    // A pending approval prompt and a team-review skip do not carry over.
    r.edit_state(|state| {
        state["questions"] =
            json!([{"id": "approval-0123456789ab", "text": "Approve?", "options": ["approve"]}]);
        state["waiting_for"] = json!("owner");
        state["team_review_skip"] = json!("sha256:synthetic");
    });

    // The fetch reads one branch: no tags and no other branches.
    git(
        &r.repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/tags/v-synthetic"],
    );
    git(
        &r.repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/side"],
    );
    // The push itself sets the local tracking ref; only the fetch could set it again.
    git(&r.repo.0, &["update-ref", "-d", "refs/remotes/origin/side"]);
    let reply = r.rebase();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["moved"], true, "{reply}");
    assert_eq!(git(&r.repo.0, &["tag", "--list"]), "");
    assert_eq!(
        git(&r.repo.0, &["for-each-ref", "refs/remotes/origin/side"]),
        ""
    );
    assert_eq!(reply["from"], r.base, "{reply}");
    assert_eq!(reply["to"], tip, "{reply}");
    assert_eq!(reply["step"], "plan", "{reply}");
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("The plan approval will be asked again."),
        "{reply}"
    );
    assert_eq!(r.head(), tip);
    assert_eq!(r.tracking(), tip);
    assert_eq!(git(&r.repo.0, &["branch", "--show-current"]), "try");
    assert_eq!(std::fs::read_to_string(&spec).unwrap(), "# Draft\n");
    assert!(r.repo.0.join("merged.md").is_file());

    let state = r.state();
    assert_eq!(state["signal_base"]["base"], tip, "{state}");
    assert_eq!(state["signal_base"]["start_head"], tip, "{state}");
    assert_eq!(state["questions"], json!([]), "{state}");
    assert_eq!(state["waiting_for"], "agent", "{state}");
    assert!(state.get("team_review_skip").is_none(), "{state}");
    let moves = state["rebases"].as_array().unwrap().clone();
    assert_eq!(moves.len(), 1, "{state}");
    assert_eq!(moves[0]["from"], r.base);
    assert_eq!(moves[0]["to"], tip);
    assert_eq!(moves[0]["step"], "plan");
    assert_eq!(
        std::fs::read_to_string(r.dir().join("base"))
            .unwrap()
            .trim(),
        tip
    );
    let signals: Value =
        serde_json::from_slice(&std::fs::read(r.dir().join("signals.json")).unwrap()).unwrap();
    assert_eq!(signals["base"], tip, "{signals}");
    assert_eq!(
        signals["startHead"]
            .as_str()
            .or(signals["start_head"].as_str()),
        Some(tip.as_str()),
        "{signals}"
    );
    let log = std::fs::read_to_string(r.dir().join("log.jsonl")).unwrap();
    assert!(
        log.lines().any(|line| {
            let entry: Value = serde_json::from_str(line).unwrap();
            entry["event"] == "rebase" && entry["from"] == r.base && entry["to"] == tip
        }),
        "{log}"
    );
    let record = adlc::run_record::build(&serde_json::from_value(state).unwrap());
    assert_eq!(
        record["decisions"],
        json!([{"id": "rebase", "kind": "rebase", "source": "agent", "step": "plan",
                "from": r.base, "to": tip, "answer": "rebase", "answeredAt": moves[0]["at"]}]),
        "{record}"
    );

    // The run goes on at the same step, on the new base.
    let next = call(&r.engine, "next");
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(next["step"], "plan", "{next}");
}

#[test]
fn an_unchanged_default_branch_moves_nothing() {
    let r = planning_run();
    let reply = r.rebase();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["moved"], false, "{reply}");
    assert_eq!(r.head(), r.base);
    assert!(r.state().get("rebases").is_none());
}

#[test]
fn a_commit_past_the_base_refuses() {
    let r = planning_run();
    let tip = advance_origin(&r.remote, &[("merged.md", "Merged\n")]);
    let own = r.repo.commit("own.md", "Own work\n");
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-has-commits", "{reply}");
    assert_eq!(r.head(), own);
    assert_eq!(r.tracking(), r.base, "the refusal comes before the fetch");
    assert_ne!(r.tracking(), tip);
}

#[test]
fn a_dirty_tree_outside_the_run_folder_refuses() {
    let r = planning_run();
    advance_origin(&r.remote, &[("merged.md", "Merged\n")]);
    std::fs::write(r.repo.0.join("base.txt"), "edited\n").unwrap();
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "uncommitted-changes", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("base.txt"), "{reply}");
    assert!(
        message.starts_with("Cannot move the run onto a newer base"),
        "{reply}"
    );
    assert_eq!(r.head(), r.base);
    assert_eq!(r.tracking(), r.base);
}

#[test]
fn a_run_past_the_planning_steps_refuses() {
    // After approval and before the certificate, the agent's rebase defers to the owner's
    // move, whose checks run first; a run without a plan approval has nothing to carry. Other
    // steps are too late.
    for (steps, code, named) in [
        (
            &["premortem", "finish"][..],
            "move-not-approved",
            "approval",
        ),
        (
            &["test-first", "finish"][..],
            "move-not-approved",
            "approval",
        ),
        (&["build", "finish"][..], "move-not-approved", "approval"),
        (&["mutation", "finish"][..], "move-not-approved", "approval"),
        (&["review", "finish"][..], "move-not-approved", "approval"),
        (&["finish"][..], "rebase-too-late", "`finish`"),
    ] {
        let repo = Repo::new();
        let remote = repo.bare();
        git(
            &repo.0,
            &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
        );
        git(&repo.0, &["switch", "--quiet", "-c", "try"]);
        let base = git(&repo.0, &["rev-parse", "HEAD"]);
        let steps = steps
            .iter()
            .map(|&id| Step {
                id,
                instruction: "Call done.",
                may_write: &[],
                why: "A run whose open step comes after the planning steps.",
                check: |_| Outcome::Pass,
                dispatch: None,
            })
            .collect();
        let engine = Engine::new(repo.0.clone(), StepTable::new(steps).unwrap());
        call(&engine, "start");
        advance_origin(&remote, &[("merged.md", "Merged\n")]);
        let reply = call(&engine, "rebase");
        assert_eq!(refusal(&reply), code, "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(named),
            "{reply}"
        );
        // An approved step never sends the agent to stop and start again.
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert_eq!(next.contains("kind `stop`"), named == "`finish`", "{reply}");
        assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), base);
        assert_eq!(
            git(&repo.0, &["rev-parse", "refs/remotes/origin/main"]),
            base
        );
    }
}

#[test]
fn a_newer_base_that_changes_other_adlc_files_refuses() {
    let r = planning_run();
    let tip = advance_origin(
        &r.remote,
        &[(
            "docs/.adlc/config.json",
            r#"{"signing":{"mode":"unsigned"}}"#,
        )],
    );
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-rules-changed", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("docs/.adlc/config.json"),
        "{reply}"
    );
    assert_eq!(r.head(), r.base, "the branch does not move");
    assert_eq!(r.tracking(), tip, "the fetch ran");
    assert!(r.state().get("rebases").is_none());
}

#[test]
fn a_root_config_change_derives_the_signals_again() {
    let r = planning_run();
    let before = std::fs::read(r.dir().join("signals.json")).unwrap();
    assert!(!String::from_utf8_lossy(&before).contains("sensitive-code"));
    // The request names `export`, which the newer base marks as sensitive code. The signal adds
    // `second-opinion`, which this step table cannot run.
    advance_origin(&r.remote, &[(".adlc/config.json", CONFIG)]);
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-steps-changed", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("second-opinion"),
        "{reply}"
    );
    assert_eq!(r.head(), r.base);
    assert_eq!(std::fs::read(r.dir().join("signals.json")).unwrap(), before);
}

#[test]
fn a_changed_step_list_is_applied_and_reported() {
    let r = planning_run_with(adlc::steps::builtin());
    let before: Value =
        serde_json::from_slice(&std::fs::read(r.dir().join("signals.json")).unwrap()).unwrap();
    advance_origin(&r.remote, &[(".adlc/config.json", CONFIG)]);
    let reply = r.rebase();
    assert_eq!(reply["moved"], true, "{reply}");
    assert_eq!(reply["stepsChanged"], true, "{reply}");
    assert!(
        reply["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == "sensitive-code"),
        "{reply}"
    );
    let after: Value =
        serde_json::from_slice(&std::fs::read(r.dir().join("signals.json")).unwrap()).unwrap();
    assert_ne!(after["steps"], before["steps"], "{after}");
    assert_eq!(reply["steps"], after["steps"], "{reply}");
    assert!(after.to_string().contains("sensitive-code"), "{after}");
    assert!(
        reply["text"].as_str().unwrap().contains("its steps are"),
        "{reply}"
    );
    let log = std::fs::read_to_string(r.dir().join("log.jsonl")).unwrap();
    assert!(
        log.lines().any(|line| {
            let entry: Value = serde_json::from_str(line).unwrap();
            entry["event"] == "rebase" && entry["stepsChanged"] == true
        }),
        "{log}"
    );
}

#[test]
fn plan_files_that_name_a_lost_path_refuse() {
    let r = planning_run();
    // The old base has `base.txt`; the newer base removes it.
    let other = r.remote.with_file_name("lost-clone");
    git(
        &r.remote,
        &[
            "clone",
            "--quiet",
            r.remote.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.name", "Other Author"]);
    git(&other, &["config", "user.email", "other@example.org"]);
    git(&other, &["rm", "--quiet", "base.txt"]);
    git(
        &other,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "remove"],
    );
    git(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    let spec = r.repo.0.join(format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&r.run, None)
    ));
    std::fs::create_dir_all(spec.parent().unwrap()).unwrap();
    std::fs::write(
        &spec,
        "# Draft\n\nChange `./base.txt`, and add `new.txt`.\n",
    )
    .unwrap();
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-plan-paths", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("base.txt"), "{reply}");
    assert!(!message.contains("new.txt"), "{reply}");
    assert_eq!(reply["refusal"]["audience"], "agent", "{reply}");
    assert_eq!(r.head(), r.base);

    // After the planner drops the lost path, the run moves.
    std::fs::write(&spec, "# Draft\n\nAdd `new.txt`.\n").unwrap();
    let reply = r.rebase();
    assert_eq!(reply["moved"], true, "{reply}");
    assert!(!r.repo.0.join("base.txt").exists());
}

#[test]
fn a_rewritten_default_branch_refuses() {
    let r = planning_run();
    // Origin's main no longer holds the run base: the fetch does not force the tracking ref.
    let other = r.repo.0.join(".git/rewrite");
    git(
        &r.repo.0,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            other.to_str().unwrap(),
            "HEAD~1",
        ],
    );
    std::fs::write(other.join("rewritten.md"), "Rewritten\n").unwrap();
    git(&other, &["add", "--", "rewritten.md"]);
    git(
        &other,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "rewrite"],
    );
    git(
        &other,
        &[
            "push",
            "--quiet",
            "--force",
            "origin",
            "HEAD:refs/heads/main",
        ],
    );
    // The push from this clone already moved the local tracking ref.
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-not-forward", "{reply}");
    assert_eq!(r.head(), r.base);
    assert!(r.state().get("rebases").is_none());
}

#[test]
fn a_run_without_origin_refuses() {
    let r = planning_run();
    git(&r.repo.0, &["remote", "remove", "origin"]);
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-no-default", "{reply}");
    assert_eq!(r.head(), r.base);
}

#[test]
fn another_session_cannot_move_the_run() {
    let r = planning_run();
    advance_origin(&r.remote, &[("merged.md", "Merged\n")]);
    let reply = {
        r.engine
            .handle(&json!({"session": "someone-else", "op": "rebase", "run": r.run}))
    };
    assert_eq!(refusal(&reply), "rebase-not-holder", "{reply}");
    assert_eq!(r.head(), r.base);
}

#[test]
fn a_signed_plan_approval_in_the_chain_refuses() {
    let r = planning_run();
    advance_origin(&r.remote, &[("merged.md", "Merged\n")]);
    let statement = adlc_evidence::Statement {
        _type: adlc_evidence::STATEMENT_TYPE.into(),
        subject: vec![adlc_evidence::Subject {
            name: "change".into(),
            digest: adlc_evidence::subject(&r.repo.0, "HEAD", None).unwrap(),
        }],
        predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
        predicate: adlc_evidence::Predicate {
            ticket: r.run.clone(),
            step: "plan-approval".into(),
            eval: false,
            result: adlc_evidence::StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: adlc_evidence::Tool {
                version: "0.0.0".into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    };
    adlc_evidence::append_local(
        &r.repo.0,
        &r.run,
        statement,
        &adlc_evidence::Signer::Unsigned,
    )
    .unwrap();
    let reply = r.rebase();
    assert_eq!(refusal(&reply), "rebase-approved", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("`plan-approval`"),
        "{reply}"
    );
    assert_eq!(r.head(), r.base);
    assert_eq!(r.tracking(), r.base);
}

#[test]
fn the_moved_files_are_the_same_whatever_the_global_attributes() {
    let folder = Repo::empty();
    if adlc_conformance::test_env::in_global_attributes_children(&folder.0) {
        return;
    }
    let r = planning_run();
    let tip = advance_origin(
        &r.remote,
        &[("merged.md", "Merged\n"), ("notes/more.txt", "one\ntwo\n")],
    );
    let reply = r.rebase();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["to"], tip, "{reply}");
    assert_eq!(r.head(), tip);
    // `reset --keep` writes each file as its blob, as the trusted reader of `done` reads it.
    for (file, text) in [("merged.md", "Merged\n"), ("notes/more.txt", "one\ntwo\n")] {
        assert_eq!(
            std::fs::read(r.repo.0.join(file)).unwrap(),
            text.as_bytes(),
            "{file}"
        );
    }
}

/// A retroactive run at `plan` on branch `work`: one commit on `work.md` past origin's
/// `main`, started with no request.
fn retroactive_run() -> Run {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let remote = repo.bare();
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&repo.0, &["fetch", "--quiet", "origin"]);
    git(&repo.0, &["remote", "set-head", "origin", "main"]);
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    git(&repo.0, &["switch", "--quiet", "-c", "work"]);
    repo.commit("work.md", "Synthetic finished work\n");
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let started = { engine.handle(&json!({"session": SESSION, "op": "start"})) };
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    Run {
        repo,
        remote,
        engine,
        run,
        base,
    }
}

#[test]
fn an_retroactive_run_replays_its_commits_onto_the_newer_base() {
    let r = retroactive_run();
    let before = r.state()["retroactive"].clone();
    let old_head = r.head();
    let tip = advance_origin(&r.remote, &[("merged.md", "Merged\n")]);
    let reply = r.rebase();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["moved"], true, "{reply}");
    assert_eq!(reply["from"], r.base, "{reply}");
    assert_eq!(reply["to"], tip, "{reply}");
    let head = r.head();
    assert_ne!(head, old_head);
    assert_eq!(
        git(
            &r.repo.0,
            &["merge-base", "HEAD", "refs/remotes/origin/main"]
        ),
        tip
    );
    assert_eq!(git(&r.repo.0, &["branch", "--show-current"]), "work");
    assert!(r.repo.0.join("merged.md").is_file());
    let work = r.state()["retroactive"].clone();
    assert_eq!(work["base"], tip, "{work}");
    assert_eq!(work["head"], head, "{work}");
    assert_eq!(work["patchId"], before["patchId"], "{work}");
    assert_eq!(work["commitCount"], before["commitCount"], "{work}");
    assert_eq!(work["commits"][0]["sha"], head, "{work}");
    assert_eq!(
        std::fs::read_to_string(r.dir().join("base"))
            .unwrap()
            .trim(),
        tip
    );
    // The run goes on at the same step: the moved-work check holds on the new base.
    let next = call(&r.engine, "next");
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(next["step"], "plan", "{next}");
}

#[test]
fn an_retroactive_run_that_cannot_move_keeps_its_commits() {
    // (name, files that origin's main gains, expected refusal)
    type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);
    let rows: [Row; 2] = [
        (
            "same path",
            &[("work.md", "Other text\n")],
            "rebase-overlap",
        ),
        (
            "rules",
            &[(".adlc/rules/extra.md", "Rule\n")],
            "rebase-rules-changed",
        ),
    ];
    for (name, files, code) in rows {
        let r = retroactive_run();
        let head = r.head();
        let work = r.state()["retroactive"].clone();
        advance_origin(&r.remote, files);
        let reply = r.rebase();
        assert_eq!(refusal(&reply), code, "{name}: {reply}");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(
            next.contains("remove the run's `.adlc` files from the branch")
                && next.contains("rebase the branch onto the current default branch")
                && next.contains("with the same request"),
            "{name}: {reply}"
        );
        assert!(
            !next.contains("new run on the current default branch"),
            "{name}: {reply}"
        );
        assert_eq!(r.head(), head, "{name}");
        assert_eq!(r.state()["retroactive"], work, "{name}");
    }
}
