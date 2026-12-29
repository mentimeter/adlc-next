// adlc-lint-ignore-file run-data-reference -- The tests name synthetic run folder paths in their fixtures.
//! A person can stop an open run without advancing or certifying it.
use crate::support;

use adlc::{
    engine::Engine,
    git, run_record,
    state::{self, Question, RunStatus, WaitingFor},
    steps,
    stop::{self, Confirm},
};
use serde_json::{Value, json};
use std::path::Path;

struct Choice(bool);
impl Confirm for Choice {
    fn confirm(&mut self, text: &str) -> bool {
        for label in ["Run:", "Branch:", "Request:", "Step:", "waitingFor:"] {
            assert!(text.contains(label), "{text}");
        }
        self.0
    }
}

fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
    let mut request = json!({"session":"holder", "op":op});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    support::handle(engine, &request)
}

fn setup(label: &str) -> (adlc_conformance::fixture::Scratch, Engine, String) {
    let path = support::scratch_repo(label);
    let engine = Engine::new(path.to_path_buf(), steps::stubs());
    let reply = ask(&engine, "start", json!({"request":"Add a synthetic note"}));
    assert_eq!(reply["ok"], true, "{reply}");
    (path, engine, reply["run"].as_str().unwrap().into())
}

fn guarded(engine: &Engine, session: &str, parent: Option<&str>) -> bool {
    let reply = support::handle(
        engine,
        &json!({"session":session,"parentSession":parent,"op":"tool-before","tool":"write","args":{"filePath":"src/lib.rs","content":"note"}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    reply["decision"] == "deny"
}

fn git(path: &Path, args: &[&str]) {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn stop_during_planning_commits_plan_files() {
    let path = support::scratch_repo("stop-planning-commit");
    std::fs::write(path.join("README.md"), "Synthetic\n").unwrap();
    git(&path, &["add", "README.md"]);
    git(&path, &["commit", "-q", "-m", "Base"]);
    let engine = Engine::new(
        path.to_path_buf(),
        steps::StepTable::new(vec![steps::Step {
            id: "plan",
            instruction: "Plan the change.",
            may_write: &["**"],
            why: "Synthetic planning step",
            check: |_| steps::Outcome::Pass,
            dispatch: None,
        }])
        .unwrap(),
    );
    let started = ask(&engine, "start", json!({"request":"Add a synthetic note"}));
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let folder = adlc_evidence::run_folder::name(run, None);
    let dir = path.join(format!(".adlc/changes/{folder}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("spec.md"), "# Synthetic spec\n").unwrap();
    std::fs::write(dir.join("ticket.json"), format!("{{\"id\":\"{run}\"}}\n")).unwrap();
    let repo = git::discover(&path).unwrap();
    let mut confirm = Choice(true);
    let stopped = stop::stop(&repo, Some(run), &mut confirm).unwrap();
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert_eq!(
        git_out(&path, &["log", "-1", "--format=%s"]).trim(),
        "chore(plan): update plan files"
    );
    let changed = git_out(&path, &["diff", "--name-only", "HEAD^", "HEAD"]);
    let mut changed: Vec<String> = changed.lines().map(str::to_owned).collect();
    changed.sort_unstable();
    assert_eq!(
        changed,
        vec![
            format!(".adlc/changes/{folder}/spec.md"),
            format!(".adlc/changes/{folder}/ticket.json"),
        ]
    );
    assert!(
        git_out(
            &path,
            &[
                "status",
                "--porcelain",
                "--",
                &format!(".adlc/changes/{folder}")
            ]
        )
        .is_empty(),
        "the plan files are committed"
    );
}

#[test]
fn stop_during_planning_refuses_when_the_plan_commit_fails() {
    let path = support::scratch_repo("stop-planning-commit-fails");
    std::fs::write(path.join("README.md"), "Synthetic\n").unwrap();
    git(&path, &["add", "README.md"]);
    git(&path, &["commit", "-q", "-m", "Base"]);
    let base = git_out(&path, &["rev-parse", "HEAD"]);
    let engine = Engine::new(
        path.to_path_buf(),
        steps::StepTable::new(vec![steps::Step {
            id: "plan",
            instruction: "Plan the change.",
            may_write: &["**"],
            why: "Synthetic planning step",
            check: |_| steps::Outcome::Pass,
            dispatch: None,
        }])
        .unwrap(),
    );
    let started = ask(&engine, "start", json!({"request":"Add a synthetic note"}));
    let run = started["run"].as_str().unwrap();
    let folder = adlc_evidence::run_folder::name(run, None);
    let dir = path.join(format!(".adlc/changes/{folder}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("spec.md"), "# Synthetic spec\n").unwrap();
    std::fs::write(dir.join("ticket.json"), format!("{{\"id\":\"{run}\"}}\n")).unwrap();
    git(&path, &["config", "commit.gpgsign", "true"]);
    git(&path, &["config", "gpg.program", "false"]);
    let repo = git::discover(&path).unwrap();
    let error = stop::stop(&repo, Some(run), &mut Choice(true)).unwrap_err();
    assert_eq!(error.code, "uncommitted-changes", "{error:?}");
    assert_eq!(
        state::load(&repo.common_dir, run).unwrap().status,
        RunStatus::Open
    );
    assert_eq!(git_out(&path, &["rev-parse", "HEAD"]), base);
    assert!(
        !git_out(
            &path,
            &[
                "status",
                "--porcelain",
                "--",
                &format!(".adlc/changes/{folder}")
            ]
        )
        .is_empty()
    );
}

#[test]
fn confirmation_receives_structured_fields_without_parsing_text() {
    struct Inspect<'a> {
        run: &'a str,
        called: bool,
    }
    impl Confirm for Inspect<'_> {
        fn confirm(&mut self, _: &str) -> bool {
            panic!("expected structured confirmation")
        }
        fn confirm_run(&mut self, summary: &stop::StopSummary<'_>) -> bool {
            self.called = true;
            assert_eq!(summary.run, self.run);
            assert_eq!(summary.request, "Add a synthetic note");
            assert_eq!(summary.step, "stub-one");
            assert!(!summary.branch.is_empty());
            assert!(!summary.waiting.is_empty());
            false
        }
    }
    let (path, _, run) = setup("stop-structured-summary");
    let repo = git::discover(&path).unwrap();
    let mut confirm = Inspect {
        run: &run,
        called: false,
    };
    let error = stop::stop(&repo, Some(&run), &mut confirm).unwrap_err();
    assert!(confirm.called);
    assert_eq!(error.code, "stop-cancelled");
    assert_eq!(error.to_json()["refusal"]["audience"], "owner");
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
}

#[test]
fn stops_preserves_progress_and_waiting_clears_questions_and_logs() {
    let (path, _, run) = setup("stop-state");
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    // The run folder is on the branch, so the stop commits the record.
    std::fs::create_dir_all(path.join(format!(".adlc/changes/{run_folder}"))).unwrap();
    std::fs::write(
        path.join(format!(".adlc/changes/{run_folder}/spec.md")),
        "# Spec\n",
    )
    .unwrap();
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-q", "-m", "chore(plan): plan"]);
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let mut before = state::load(&repo.common_dir, &run).unwrap();
    before.waiting_for = WaitingFor::Owner;
    before.questions.push(Question {
        id: "handover-stub-one".into(),
        text: "Retry?".into(),
        options: vec!["retry".into(), "stop".into()],
        recommended: None,
        reason: None,
        ..Default::default()
    });
    state::save_atomic(&dir, &before).unwrap();
    // The run had a kept build folder with its switched copy and build in the system temp
    // folder. The stop removes the run's switch folder and keeps the copy and build.
    let top = path.canonicalize().unwrap();
    let root = adlc_packs::kept_folder::root_for(&top);
    let _ = std::fs::remove_dir_all(&root);
    drop(adlc_packs::kept_folder::acquire(&top).unwrap());
    adlc_conformance::test_env::wait_until_lock_free(
        &root.join(adlc_packs::kept_folder::LOCK_FILE),
    );
    let switched = root.join(adlc_packs::kept_folder::SWITCHED_DIR);
    let switch_name = "ADLC_SWITCH_0123456789ABCDEF";
    let run_switches = switched.join(switch_name);
    std::fs::create_dir_all(run_switches.join("reach")).unwrap();
    std::fs::create_dir_all(switched.join("src")).unwrap();
    std::fs::create_dir_all(switched.join("build")).unwrap();
    std::fs::create_dir_all(dir.join("mutation")).unwrap();
    std::fs::write(run_switches.join("active"), "1").unwrap();
    std::fs::write(switched.join("src/lib.rs"), "// copy\n").unwrap();
    std::fs::write(switched.join("build/out"), "built").unwrap();
    std::fs::write(
        dir.join("mutation/switched.json"),
        json!({"name": switch_name}).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join(adlc_packs::mutation::switched_folder::RECORD),
        json!({"path": switched}).to_string(),
    )
    .unwrap();
    let stopping = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let reply = stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(
        reply,
        json!({"ok":true,"run":run,"status":"stopped","step":"stub-one","sessions":["holder"],"endChildren":[],"notice":format!("**ADLC stopped the run.**\n- Your commits and the run folder stay on the branch.\n- Nothing was removed.\n\n<details>\n<summary>Details</summary>\n\nStopping keeps run {run}'s commits and its folder. It removes nothing and certifies nothing. The branch holds its folder `.adlc/changes/{run_folder}/`. ADLC cannot read the gate mode of the run base. In enforce mode, the pull request check fails while this folder is in the branch. In warn or off mode, it reports the folder and does not fail. A new run here cannot check the earlier commits while the folder is in the branch. To remove it, ask the owner. In a session that can show ADLC's page, call confirm with kind remove-stopped-run, params.run `{run}` and a short reason, and follow the reply's instruction to ask the owner. After the owner confirms, ADLC removes only that folder in one commit. In a session that cannot show the page, the owner removes the folder in one commit: `git rm -r -- .adlc/changes/{run_folder}`, then `git commit -m \"chore: remove stopped run {run}\" -- .adlc/changes/{run_folder}`. Run {run} stopped before certification. A pull request check that needs a run's certificate stays failing until a run on this branch is certified.\n\n</details>")})
    );
    assert!(
        !run_switches.exists(),
        "the stop leaves the run's switch folder"
    );
    assert!(switched.join("src/lib.rs").is_file());
    assert!(switched.join("build/out").is_file());
    assert!(
        !dir.join(adlc_packs::mutation::switched_folder::RECORD)
            .exists()
    );
    let _ = std::fs::remove_dir_all(&root);
    let mut expected = before;
    expected.status = RunStatus::Stopped;
    expected.questions.clear();
    expected.stopped = Some(json!({
        "by":"owner","moment":"stub-one","policy":"stop","question":null,
        "reason":"The owner stopped this run."
    }));
    let saved = state::load(&repo.common_dir, &run).unwrap();
    // The run record takes the stop time and step from these fields.
    let stopped_at = saved.stopped_at.expect("the stop records its time");
    assert!(stopped_at >= stopping, "{stopped_at} < {stopping}");
    expected.stopped_at = Some(stopped_at);
    expected.stopped_step = Some("stub-one".into());
    // After the stop, ADLC commits the run record on its ref, off the run branch.
    let written = saved
        .run_record
        .clone()
        .expect("the stop writes the record");
    let head = git_out(&path, &["rev-parse", "HEAD"]);
    assert_eq!(
        written.commit,
        git_out(&path, &["rev-parse", &format!("refs/adlc/record/{run}")]).trim()
    );
    let record = run_record::bytes(&saved);
    assert_eq!(written.sha256, adlc_evidence::sha256(&record));
    let committed = git_out(
        &path,
        &[
            "show",
            &format!(
                "refs/adlc/record/{run}:{}",
                run_record::path(saved.folder())
            ),
        ],
    );
    assert_eq!(committed.as_bytes(), record);
    let parsed: Value = serde_json::from_slice(&record).unwrap();
    let last = parsed["decisions"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["kind"], "stop");
    assert_eq!(last["step"], "stub-one");
    assert_eq!(
        git_out(&path, &["status", "--porcelain"]),
        "",
        "the tree stays clean"
    );
    expected.run_record = Some(written.clone());
    // A resumption checks the branch against the tip that the stop saved.
    expected.stopped_head = Some(head.trim().to_owned());
    // Notifications are on by default, so the stop is the last notified moment.
    expected.last_notified_moment = Some("stopped".to_owned());
    assert_eq!(saved, expected);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let lines: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // A notification may add its own event; find the record event and the stop request by kind.
    let written_event = lines
        .iter()
        .rev()
        .find(|line| line["event"] == "run-record")
        .unwrap();
    assert_eq!(written_event["event"], "run-record");
    assert_eq!(written_event["moment"], "stop");
    assert_eq!(written_event["outcome"], "written");
    assert_eq!(written_event["commit"], json!(written.commit));
    let entry = lines
        .iter()
        .rev()
        .find(|line| line["request"]["op"] == "stop")
        .unwrap();
    assert!(entry["ts"].is_number());
    assert_eq!(
        entry["request"],
        json!({"op":"stop","session":"cli","run":run,"source":"terminal"})
    );
    assert_eq!(entry["reply"], reply);
}

#[test]
fn a_stop_on_an_unborn_branch_writes_the_record_ref() {
    let (path, _, run) = setup("stop-record-unborn");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let reply = stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(reply["status"], "stopped", "{reply}");
    let saved = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(saved.status, RunStatus::Stopped);
    let written = saved.run_record.expect("the record is on its ref");
    assert_eq!(
        written.commit,
        git_out(&path, &["rev-parse", &format!("refs/adlc/record/{run}")]).trim()
    );
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let event: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(event["event"], "run-record");
    assert_eq!(event["outcome"], "written");
    assert_eq!(event["commit"], json!(written.commit));
}

#[test]
fn a_stop_adds_no_run_folder_to_a_branch_without_one() {
    let (path, _, run) = setup("stop-record-no-folder");
    git(&path, &["commit", "-q", "--allow-empty", "-m", "Base"]);
    let head = git_out(&path, &["rev-parse", "HEAD"]);
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let reply = stop::stop(&repo, None, &mut Choice(true)).unwrap();
    // The branch holds no run folder, so the notice names no folder to remove.
    let notice = reply["notice"].as_str().unwrap();
    assert!(
        !notice.contains("remove-stopped-run") && !notice.contains(".adlc/changes/"),
        "{notice}"
    );
    assert_eq!(
        git_out(&path, &["rev-parse", "HEAD"]),
        head,
        "no record commit"
    );
    let saved = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(saved.run_record, None);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let event: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(event["event"], "run-record");
    assert_eq!(event["outcome"], "skipped");
}

/// Commits the run folder and certifies HEAD with an unsigned certificate. Returns the branch.
fn certify(path: &Path, run: &str) -> String {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = path.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spec.md"), "# Spec\n").unwrap();
    git(path, &["add", "-A"]);
    git(path, &["commit", "-q", "-m", "Certified change"]);
    let branch = git_out(path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .trim()
        .to_owned();
    let report = adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: path,
        ticket: run,
        branch: Some(&branch),
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert_eq!(report.event, "certificate", "{report:?}");
    branch
}

fn git_input(dir: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    let mut child = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8(output.stdout).unwrap()
}

fn last_log_event(dir: &Path) -> Value {
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    serde_json::from_str(log.lines().last().unwrap()).unwrap()
}

/// Adds a `feedback-round` statement after the certificate, as `reopen` does. The stop reads
/// only the steps and subjects of the chain, so an unsigned statement commit stands in for it.
fn open_feedback_round(path: &Path, run: &str) {
    let chain = adlc_evidence::read_chain(path, run).unwrap();
    let (previous, bytes) = chain.last().unwrap();
    let mut statement: Value = serde_json::from_slice(bytes).unwrap();
    statement["predicate"]["step"] = json!(adlc_evidence::FEEDBACK_ROUND_STEP);
    let file = path.join("statement.json");
    std::fs::write(&file, serde_json::to_vec(&statement).unwrap()).unwrap();
    let blob = git_out(path, &["hash-object", "-w", "statement.json"]);
    std::fs::remove_file(&file).unwrap();
    let tree = git_input(
        path,
        &["mktree"],
        &format!("100644 blob {}\tstatement.json\n", blob.trim()),
    );
    let round = git_out(
        path,
        &["commit-tree", tree.trim(), "-p", previous, "-m", "round"],
    );
    git(
        path,
        &["update-ref", &format!("refs/adlc/cert/{run}"), round.trim()],
    );
}

#[test]
fn a_stop_right_after_reopen_keeps_the_branch_at_the_certified_commit() {
    let (path, _, run) = setup("stop-record-reopened");
    certify(&path, &run);
    open_feedback_round(&path, &run);
    let certified = git_out(&path, &["rev-parse", "HEAD"]);
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(
        git_out(&path, &["rev-parse", "HEAD"]),
        certified,
        "the round has no new commit, so the tip is still certified"
    );
    let saved = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(saved.status, RunStatus::Stopped);
    assert_eq!(saved.run_record, None);
    let event = last_log_event(&dir);
    assert_eq!(event["outcome"], "skipped");
    assert!(
        event["reason"].as_str().unwrap().contains("certified"),
        "{event}"
    );
}

#[test]
fn a_stop_in_a_feedback_round_with_new_commits_commits_the_record() {
    let (path, _, run) = setup("stop-record-round");
    certify(&path, &run);
    open_feedback_round(&path, &run);
    // The round's fix is a new commit that no certificate names yet.
    std::fs::write(path.join("fix.txt"), "fix\n").unwrap();
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-q", "-m", "Round fix"]);
    let fix = git_out(&path, &["rev-parse", "HEAD"]);
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    stop::stop(&repo, None, &mut Choice(true)).unwrap();
    let saved = state::load(&repo.common_dir, &run).unwrap();
    let written = saved.run_record.expect("the stop writes the record");
    assert_eq!(
        written.commit,
        git_out(&path, &["rev-parse", &format!("refs/adlc/record/{run}")]).trim()
    );
    assert_eq!(
        git_out(&path, &["rev-parse", "HEAD"]).trim(),
        fix.trim(),
        "the record stays off the branch"
    );
    assert_eq!(last_log_event(&dir)["outcome"], "written");
}

#[test]
fn a_stop_after_certification_keeps_the_branch_at_the_certified_commit() {
    let (path, _, run) = setup("stop-record-certified");
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    // The finish committed the record with the answers up to certification.
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.answers.push(state::Answer {
        question: "handover-build".into(),
        text: "accept".into(),
        reply: None,
        by: state::AnswerBy::Owner,
        at: 10,
    });
    let folder = path.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spec.md"), "# Spec\n").unwrap();
    let certified_bytes = run_record::bytes(&st);
    std::fs::write(path.join(run_record::path(st.folder())), &certified_bytes).unwrap();
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-q", "-m", "Certified change"]);
    let certified = git_out(&path, &["rev-parse", "HEAD"]).trim().to_owned();
    st.run_record = Some(run_record::Written {
        commit: certified.clone(),
        sha256: adlc_evidence::sha256(&certified_bytes),
    });
    let branch = git_out(&path, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let report = adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: &path,
        ticket: &run,
        branch: Some(branch.trim()),
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert_eq!(report.event, "certificate", "{report:?}");
    assert_eq!(report.subject.as_deref(), Some(certified.as_str()));
    // The owner answers during the pull-request step, after certification.
    st.answers.push(state::Answer {
        question: "handover-pull-request".into(),
        text: "accept".into(),
        reply: Some("looks fine".into()),
        by: state::AnswerBy::Owner,
        at: 20,
    });
    state::save_atomic(&dir, &st).unwrap();
    let reply = stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert_eq!(
        git_out(&path, &["rev-parse", "HEAD"]).trim(),
        certified,
        "the stop adds no commit after the certified commit"
    );
    assert_eq!(
        git_out(
            &path,
            &["rev-parse", &format!("refs/heads/{}", branch.trim())]
        )
        .trim(),
        certified
    );
    assert_eq!(
        git_out(
            &path,
            &["show", &format!("HEAD:{}", run_record::path(st.folder()))]
        )
        .as_bytes(),
        certified_bytes,
        "the committed copy stays the record at certification"
    );
    assert_eq!(git_out(&path, &["status", "--porcelain"]), "");
    // Run state keeps the answer given after certification and the stop.
    let saved = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(saved.run_record, st.run_record);
    let record = run_record::build(&saved);
    let decisions = record["decisions"].as_array().unwrap();
    let ids: Vec<&str> = decisions
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["handover-build", "handover-pull-request", "stop"]);
    assert_eq!(decisions[1]["reply"], "looks fine");
    assert_eq!(decisions[2]["step"], "stub-one");
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let event: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(event["event"], "run-record");
    assert_eq!(event["moment"], "stop");
    assert_eq!(event["outcome"], "skipped");
    assert!(
        event["reason"].as_str().unwrap().contains("certified"),
        "{event}"
    );
    assert!(event.get("commit").is_none(), "{event}");
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let output = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn releases_holder_ancestors_and_subagents_but_not_another_runs_guard() {
    let (path, engine, run) = setup("stop-guard");
    let repo = git::discover(&path).unwrap();
    state::record_parent(&repo.common_dir, "holder", "root").unwrap();
    let linked = support::handle(
        &engine,
        &json!({
            "session": "holder",
            "parentSession": "root",
            "leaderSession": "root",
            "op": "tool-before",
            "tool": "read",
            "args": {"filePath": "README.md"}
        }),
    );
    assert_eq!(linked["decision"], "allow", "{linked}");
    for (session, parent) in [
        ("holder", None),
        ("root", None),
        ("child", Some("holder")),
        ("sibling", Some("root")),
    ] {
        assert!(guarded(&engine, session, parent), "{session}");
    }
    stop::stop(&repo, Some(&run), &mut Choice(true)).unwrap();
    for session in ["holder", "root", "child", "sibling"] {
        assert!(!guarded(&engine, session, None), "{session}");
    }

    let next = ask(&engine, "start", json!({"request":"Another note"}));
    assert_eq!(next["ok"], true, "{next}");
    let second = next["run"].as_str().unwrap();
    let mut first = state::load(&repo.common_dir, &run).unwrap();
    first.status = RunStatus::Open;
    state::save_atomic(&state::run_dir(&repo.common_dir, &run), &first).unwrap();
    stop::stop(&repo, Some(second), &mut Choice(true)).unwrap();
    assert!(guarded(&engine, "holder", None));
    assert!(guarded(&engine, "child", None));
}

#[test]
fn refuses_finished_and_stopped_without_confirmation() {
    struct Never;
    impl Confirm for Never {
        fn confirm(&mut self, _: &str) -> bool {
            panic!("closed run must not prompt")
        }
    }
    let (path, _, run) = setup("stop-closed");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let resume = format!(
        "Tell the owner that run {run} is stopped. To continue it, offer the resume page: the owner confirms kind resume with params.run `{run}` on ADLC's page in an OpenCode chat. Give the terminal command `adlc-next resume --run {run}` only when the owner asks. To begin again, call start <request>."
    );
    for (status, code, next) in [
        (
            RunStatus::Finished,
            "run-finished",
            "Call start <request> to begin a new run.",
        ),
        (RunStatus::Stopped, "run-stopped", resume.as_str()),
    ] {
        let mut st = state::load(&repo.common_dir, &run).unwrap();
        st.status = status;
        state::save_atomic(&dir, &st).unwrap();
        let error = stop::stop(&repo, Some(&run), &mut Never).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.next, next);
        assert_eq!(state::load(&repo.common_dir, &run).unwrap(), st);
    }
}

#[test]
fn resolves_this_branch_or_explicit_id_from_another_worktree() {
    let (path, _, run) = setup("stop-worktree");
    git(&path, &["commit", "--allow-empty", "-qm", "Synthetic base"]);
    let other = path.join("other-worktree");
    git(
        &path,
        &["worktree", "add", "-qb", "other", other.to_str().unwrap()],
    );
    let repo = git::discover(&other).unwrap();
    assert_eq!(
        stop::stop(&repo, None, &mut Choice(true)).unwrap_err().code,
        "no-run"
    );
    git(&other, &["checkout", "--detach", "--quiet"]);
    let repo = git::discover(&other).unwrap();
    assert_eq!(
        stop::stop(&repo, None, &mut Choice(true)).unwrap_err().code,
        "no-run"
    );
    assert_eq!(
        stop::stop(&repo, Some(&run), &mut Choice(true)).unwrap()["run"],
        run
    );
}

#[test]
fn cancellation_changes_neither_state_nor_log() {
    let (path, _, run) = setup("stop-cancel");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let log = std::fs::read(dir.join("log.jsonl")).unwrap();
    let error = stop::stop(&repo, None, &mut Choice(false)).unwrap_err();
    assert_eq!(error.code, "stop-cancelled");
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), log);
}

#[test]
fn busy_run_waits_until_the_holder_releases_the_lock() {
    let (path, _, run) = setup("stop-busy");
    let repo = git::discover(&path).unwrap();
    let lock = state::lock(&state::run_dir(&repo.common_dir, &run)).unwrap();
    struct Notify(std::sync::mpsc::Sender<()>);
    impl Confirm for Notify {
        fn confirm(&mut self, _: &str) -> bool {
            self.0.send(()).unwrap();
            true
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (finished_while_locked, reply) = std::thread::scope(|scope| {
        let stop = scope.spawn(|| stop::stop(&repo, None, &mut Notify(tx)));
        rx.recv().unwrap();
        // Outlast the former three-second refusal, then release the holder.
        std::thread::sleep(std::time::Duration::from_millis(3250));
        let finished = stop.is_finished();
        drop(lock);
        (finished, stop.join().unwrap())
    });
    assert!(
        !finished_while_locked,
        "stop must wait for the holder: {reply:?}"
    );
    assert_eq!(reply.unwrap()["status"], "stopped");
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Stopped
    );
}

#[test]
fn dashboard_stop_refuses_a_busy_run_instead_of_waiting() {
    let (path, _, run) = setup("stop-dashboard-busy");
    let repo = git::discover(&path).unwrap();
    let lock = state::lock(&state::run_dir(&repo.common_dir, &run)).unwrap();
    let error = stop::stop_from_dashboard(&repo, &run, &mut Choice(true), None).unwrap_err();
    assert_eq!(error.code, "run-busy");
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
    drop(lock);
    let reply = stop::stop_from_dashboard(&repo, &run, &mut Choice(true), None).unwrap();
    assert_eq!(reply["status"], "stopped");
}

#[test]
fn refuses_state_closed_by_the_lock_holder_while_stop_waits() {
    for (status, code) in [
        (RunStatus::Finished, "run-finished"),
        (RunStatus::Stopped, "run-stopped"),
    ] {
        let (path, _, run) = setup("stop-closed-while-waiting");
        let repo = git::discover(&path).unwrap();
        let dir = state::run_dir(&repo.common_dir, &run);
        let lock = state::lock(&dir).unwrap();
        struct Notify(std::sync::mpsc::Sender<()>);
        impl Confirm for Notify {
            fn confirm(&mut self, _: &str) -> bool {
                self.0.send(()).unwrap();
                true
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (reply, expected_state, expected_log) = std::thread::scope(|scope| {
            let stop = scope.spawn(|| stop::stop(&repo, Some(&run), &mut Notify(tx)));
            rx.recv().unwrap();
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.status = status;
            st.waiting_for = WaitingFor::Owner;
            st.questions.push(Question {
                id: "handover-stub-one".into(),
                text: "Keep this?".into(),
                options: vec![],
                recommended: None,
                reason: None,
                ..Default::default()
            });
            state::save_atomic(&dir, &st).unwrap();
            let saved = std::fs::read(dir.join("state.json")).unwrap();
            let log = std::fs::read(dir.join("log.jsonl")).unwrap();
            drop(lock);
            (stop.join().unwrap(), saved, log)
        });
        assert_eq!(reply.unwrap_err().code, code);
        assert_eq!(
            std::fs::read(dir.join("state.json")).unwrap(),
            expected_state
        );
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), expected_log);
    }
}

#[test]
fn stopped_run_cannot_finish_or_answer_and_start_begins_again() {
    let (path, engine, run) = setup("stop-lifecycle");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.questions.push(Question {
        id: "handover-stub-one".into(),
        text: "Retry?".into(),
        options: vec!["retry".into(), "stop".into()],
        recommended: None,
        reason: None,
        ..Default::default()
    });
    state::save_atomic(&dir, &st).unwrap();
    stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(
        ask(&engine, "done", json!({"run":run}))["refusal"]["code"],
        "run-stopped"
    );
    assert_eq!(
        ask(
            &engine,
            "answer",
            json!({"run":run,"question":"handover-stub-one","text":"retry"})
        )["refusal"]["code"],
        "run-stopped"
    );
    // The run-stopped refusal from done above is the proof: these stub steps
    // never issue a certificate, so an empty ref list alone cannot prove it.
    let refs = adlc_conformance::test_env::git()
        .args(["for-each-ref", "refs/adlc/cert/"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert!(refs.stdout.is_empty());
    let started = ask(&engine, "start", json!({"request":"Begin again"}));
    assert_eq!(started["ok"], true, "{started}");
    assert_ne!(started["run"], run);
    assert_eq!(started["step"], "stub-one");
}

#[test]
fn validates_explicit_ids() {
    let (path, _, _) = setup("stop-id");
    let repo = git::discover(&path).unwrap();
    for (id, code) in [
        ("../outside", "bad-request"),
        ("T-00000000000000000000000000", "unknown-run"),
    ] {
        assert_eq!(
            stop::stop(&repo, Some(id), &mut Choice(true))
                .unwrap_err()
                .code,
            code
        );
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Write `current` to `src/note.rs` and journal `original` and `mutant` as the mutator does.
fn leave_mutant(top: &Path, dir: &Path, original: &[u8], mutant: &[u8], current: &[u8]) {
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::write(top.join("src/note.rs"), current).unwrap();
    let state = dir.join("mutation");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), original).unwrap();
    std::fs::write(
        state.join("restore.json"),
        json!({"file":"src/note.rs","originalSha256":sha256(original),"mutantSha256":sha256(mutant)})
            .to_string(),
    )
    .unwrap();
}

const ORIGINAL: &[u8] = b"fn note() -> bool { 1 < 2 }\n";
const MUTANT: &[u8] = b"fn note() -> bool { 1 <= 2 }\n";

#[test]
fn stop_restores_a_mutant_that_matches_the_journal_and_status_names_it_first() {
    let (path, engine, run) = setup("stop-mutant-left");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    leave_mutant(&path, &dir, ORIGINAL, MUTANT, MUTANT);
    let status = ask(&engine, "status", json!({}));
    assert_eq!(status["mutantLeftover"]["file"], "src/note.rs", "{status}");
    assert_eq!(status["mutantLeftover"]["state"], "mutant", "{status}");
    let next = status["mutantLeftover"]["next"].as_str().unwrap();
    assert!(
        next.contains("adlc-next stop") && next.contains("src/note.rs"),
        "{next}"
    );
    let reply = stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(reply["status"], "stopped");
    assert_eq!(reply["restoredMutant"], "src/note.rs");
    assert_eq!(std::fs::read(path.join("src/note.rs")).unwrap(), ORIGINAL);
    assert!(!dir.join("mutation/restore.json").exists());
    assert!(!dir.join("mutation/restore.bin").exists());
    let status = ask(&engine, "status", json!({}));
    assert!(status.get("mutantLeftover").is_none(), "{status}");
}

#[test]
fn stop_refuses_and_keeps_an_edit_made_after_the_mutant() {
    let edited: &[u8] = b"fn note() -> bool { later_edit() }\n";
    let (path, engine, run) = setup("stop-mutant-changed");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    leave_mutant(&path, &dir, ORIGINAL, MUTANT, edited);
    let status = ask(&engine, "status", json!({}));
    let leftover = &status["mutantLeftover"];
    assert_eq!(leftover["file"], "src/note.rs", "{status}");
    assert_eq!(leftover["state"], "changed", "{status}");
    assert!(
        leftover["next"]
            .as_str()
            .unwrap()
            .contains("Save your later edits to `src/note.rs`"),
        "{status}"
    );
    let before = state::load(&repo.common_dir, &run).unwrap();
    struct Never;
    impl Confirm for Never {
        fn confirm(&mut self, _: &str) -> bool {
            panic!("the refusal comes before the confirmation")
        }
    }
    let refusal = stop::stop(&repo, None, &mut Never).unwrap_err();
    assert_eq!(refusal.code, "mutant-leftover");
    assert!(
        refusal.message.contains("src/note.rs"),
        "{}",
        refusal.message
    );
    assert!(refusal.next.contains("src/note.rs"), "{}", refusal.next);
    assert!(
        refusal.next.contains("adlc-next stop again"),
        "{}",
        refusal.next
    );
    assert_eq!(std::fs::read(path.join("src/note.rs")).unwrap(), edited);
    assert!(dir.join("mutation/restore.json").exists());
    assert!(dir.join("mutation/restore.bin").exists());
    assert_eq!(state::load(&repo.common_dir, &run).unwrap(), before);
}

#[test]
fn stop_refuses_when_the_saved_original_does_not_match_the_journal() {
    let (path, _, run) = setup("stop-mutant-bad-backup");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    leave_mutant(&path, &dir, ORIGINAL, MUTANT, MUTANT);
    std::fs::write(dir.join("mutation/restore.bin"), b"damaged").unwrap();
    let refusal = stop::stop(&repo, None, &mut Choice(true)).unwrap_err();
    assert_eq!(refusal.code, "mutant-leftover");
    assert!(refusal.next.contains("src/note.rs"), "{}", refusal.next);
    assert_eq!(std::fs::read(path.join("src/note.rs")).unwrap(), MUTANT);
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
}
