use crate::fixture as signing_fixture;
use crate::support;
use adlc_conformance::model_stub::{Response, Stub};
use adlc_core::{
    approve::{self, Confirm, approve},
    engine::Engine,
    git, planning, state, steps,
};
use adlc_evidence::*;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
};

fn git_cmd(repo: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .current_dir(repo)
        .env("HOME", repo)
        .env("USERPROFILE", repo)
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
thread_local! {
    static FORWARDS: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn remember_forward(reply: &Value) {
    if reply["forward"].is_string() {
        FORWARDS.with(|forwards| {
            let mut forwards = forwards.borrow_mut();
            forwards.push(reply["forward"].clone());
            if forwards.len() > 64 {
                forwards.remove(0);
            }
        });
    }
}

fn with_forwards(request: &Value) -> Value {
    let mut request = request.clone();
    if request.get("nonces").is_none() {
        FORWARDS.with(|forwards| request["nonces"] = json!(*forwards.borrow()));
    }
    request
}

fn forwarded_chat(repo: &git::Repo, request: &Value) -> Value {
    approve::chat(repo, &with_forwards(request))
}

fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
    let mut req = json!({"session":"synthetic", "op":op});
    for (key, value) in extra.as_object().unwrap() {
        req[key] = value.clone();
    }
    let mut output = Vec::new();
    {
        adlc_core::serve::serve(
            engine,
            std::io::Cursor::new(format!("{req}\n")),
            &mut output,
        )
    }
    .unwrap();
    let mut reply: Value = serde_json::from_slice(&output).unwrap();
    reply.as_object_mut().unwrap().remove("id");
    remember_forward(&reply);
    reply
}
fn setup() -> (Engine, adlc_conformance::fixture::Scratch, String, Value) {
    setup_with_table(steps::planning())
}

fn setup_with_table(
    table: steps::StepTable,
) -> (Engine, adlc_conformance::fixture::Scratch, String, Value) {
    setup_with_start(table, json!({}))
}

/// A run at `plan-approval` whose adapter reported the chat approval prompt.
fn setup_chat() -> (Engine, adlc_conformance::fixture::Scratch, String, Value) {
    setup_with_start(
        steps::planning(),
        json!({"capabilities": {"approvalPrompt": true}}),
    )
}

fn setup_with_start(
    table: steps::StepTable,
    start: Value,
) -> (Engine, adlc_conformance::fixture::Scratch, String, Value) {
    FORWARDS.with(|forwards| forwards.borrow_mut().clear());
    let repo = support::scratch_repo("approval-signing");
    git_cmd(&repo, &["config", "user.name", "Synthetic"]);
    git_cmd(&repo, &["config", "user.email", "a@example.org"]);
    git_cmd(
        &repo,
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"],
    );
    let engine = Engine::new(repo.path.clone(), table)
        .with_settings(Some(repo.join(".git/personal/settings.json")));
    let mut start = start;
    start["request"] = json!("Synthetic change");
    let run = ask(&engine, "start", start)["run"]
        .as_str()
        .unwrap()
        .to_string();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let dir = repo.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"npm test"}}"#,
    )
    .unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        dir.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    let first = ask(&engine, "done", json!({}));
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    assert_eq!(ask(&engine, "done", json!({}))["step"], "questions");
    let reply = ask(&engine, "done", json!({}));
    assert_eq!(reply["step"], "plan-approval");
    (engine, repo, run, reply)
}
struct Yes;
impl Confirm for Yes {
    fn confirm(&mut self, text: &str, digest: &str) -> bool {
        assert!(text.contains("Done when"));
        assert!(digest.starts_with("sha256:"));
        true
    }
}

fn unchecked_approval_table() -> steps::StepTable {
    let planning = planning::table();
    let mut table: Vec<_> = planning
        .steps()
        .iter()
        .map(|step| steps::Step {
            id: step.id,
            instruction: step.instruction,
            may_write: step.may_write,
            why: step.why,
            check: step.check,
            dispatch: step.dispatch,
        })
        .collect();
    table.extend(["handoff", "finish"].into_iter().map(|id| steps::Step {
        id,
        instruction: "Call done.",
        may_write: &[],
        why: "Exercise unchecked approval handoff.",
        check: |_| steps::Outcome::Pass,
        dispatch: None,
    }));
    steps::StepTable::new(table).unwrap()
}

/// `None` when ssh-keygen is missing and the test skips; [`support::signing::ssh`] says why.
fn signed_unchecked_approval() -> Option<(Engine, adlc_conformance::fixture::Scratch, String, Value)>
{
    let setup = setup_with_table(unchecked_approval_table());
    if !support::signing::ssh(&setup.1) {
        return None;
    }
    std::fs::write(
        setup.1.join(".adlc/config.json"),
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    put_evidence(
        &setup.1,
        &setup.2,
        EvidenceKind::Lesson,
        b"Synthetic approval evidence\n",
    )
    .unwrap();
    set_reviewed(&setup.1, &setup.2, "HEAD").unwrap();
    Some(setup)
}

fn approval_remote(repo: &Path) -> std::path::PathBuf {
    let remote = repo.join(".git/publication-remote.git");
    git_cmd(
        repo,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=master",
            remote.to_str().unwrap(),
        ],
    );
    git_cmd(repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
    remote
}

#[test]
fn signed_approval_publishes_all_refs_before_unchecked_steps() {
    if signing_fixture::isolated(
        "approval_signing::signed_approval_publishes_all_refs_before_unchecked_steps",
    ) {
        return;
    }
    let Some((engine, repo, run, _)) = signed_unchecked_approval() else {
        return;
    };
    let remote = approval_remote(&repo);
    let discovered = git::discover(&repo).unwrap();
    let commit = approve(&discovered, &run, &mut Yes).unwrap();
    assert!(signature_shaped(&repo, &commit).unwrap());
    assert_eq!(
        local_refs(&remote, &run).unwrap(),
        local_refs(&repo, &run).unwrap()
    );
    // Successful approval acknowledges all refs. With nothing pending, its
    // unchecked handoff must not need a reachable origin again.
    git_cmd(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            repo.join(".git/missing.git").to_str().unwrap(),
        ],
    );
    assert_eq!(ask(&engine, "done", json!({}))["step"], "handoff");
    assert_eq!(ask(&engine, "done", json!({}))["step"], "finish");
    let chain = read_chain(&remote, &run).unwrap();
    assert_eq!(chain.len(), 1, "no closing statement yet");
    assert_eq!(chain[0].0, commit);
}

#[cfg(unix)]
#[test]
fn unchecked_done_retries_a_local_approval_after_failed_publication() {
    if signing_fixture::isolated(
        "approval_signing::unchecked_done_retries_a_local_approval_after_failed_publication",
    ) {
        return;
    }
    let Some((engine, repo, run, _)) = signed_unchecked_approval() else {
        return;
    };
    let discovered = git::discover(&repo).unwrap();
    // Approval without origin remains local; the later unchecked done must
    // publish it once origin is configured, even though this done adds no refs.
    let commit = approve(&discovered, &run, &mut Yes).unwrap();
    let remote = approval_remote(&repo);
    // Reject at the ref policy: local destination hooks are deliberately disabled.
    git_cmd(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let failed = ask(&engine, "done", json!({}));
    assert_eq!(failed["refusal"]["code"], "evidence", "{failed}");
    assert_eq!(ask(&engine, "next", json!({}))["step"], "plan-approval");
    assert!(local_refs(&remote, &run).unwrap().is_empty());
    git_cmd(&remote, &["config", "--unset", "receive.hideRefs"]);
    let retry = ask(&engine, "done", json!({}));
    assert_eq!(retry["step"], "handoff", "{retry}");
    assert_eq!(
        local_refs(&remote, &run).unwrap(),
        local_refs(&repo, &run).unwrap()
    );
    let chain = read_chain(&remote, &run).unwrap();
    assert_eq!(chain.len(), 1);
    assert_eq!(chain[0].0, commit);
}

#[cfg(unix)]
#[test]
fn approve_retry_publishes_all_refs_without_another_approval() {
    if signing_fixture::isolated(
        "approval_signing::approve_retry_publishes_all_refs_without_another_approval",
    ) {
        return;
    }
    let Some((_, repo, run, _)) = signed_unchecked_approval() else {
        return;
    };
    let discovered = git::discover(&repo).unwrap();
    let remote = approval_remote(&repo);
    git_cmd(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    assert!(approve(&discovered, &run, &mut Yes).is_err());
    let before = read_chain(&repo, &run).unwrap();
    assert_eq!(before.len(), 1);
    git_cmd(&remote, &["config", "--unset", "receive.hideRefs"]);
    let commit = approve(&discovered, &run, &mut Yes).unwrap();
    assert_eq!(before, read_chain(&repo, &run).unwrap());
    assert_eq!(commit, before[0].0);
    assert_eq!(
        local_refs(&remote, &run).unwrap(),
        local_refs(&repo, &run).unwrap()
    );
}

struct During<F>(F);
impl<F: FnMut()> Confirm for During<F> {
    fn confirm(&mut self, _: &str, _: &str) -> bool {
        (self.0)();
        true
    }
}

#[test]
fn approval_preserves_state_written_during_confirmation() {
    let (engine, repo, run, _) = setup();
    let mut engine = Some(engine);
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, &run);
    let mut confirm = During(|| {
        // This operation must complete while the person reads: no lock is held.
        let engine = engine.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let task = std::thread::spawn(move || {
            let reply = support::handle(&engine, &json!({"session":"resumed", "op":"next"}));
            let _ = send.send(reply);
        });
        let reply = receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("an engine operation must not block during confirmation");
        task.join().unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        let mut st = state::load(&discovered.common_dir, &run).unwrap();
        st.flail.insert("build".into(), 2);
        st.nudges.insert("plan-approval".into(), 1);
        st.answers.push(state::Answer {
            reply: None,
            question: "other".into(),
            text: "verbatim".into(),
            by: state::AnswerBy::Owner,
            at: 0,
        });
        state::save_atomic(&dir, &st).unwrap();
    });
    approve(&discovered, &run, &mut confirm).unwrap();
    let st = state::load(&discovered.common_dir, &run).unwrap();
    assert_eq!(st.session, "resumed");
    assert_eq!(st.flail.get("build"), Some(&2));
    assert_eq!(st.nudges.get("plan-approval"), Some(&1));
    assert!(
        st.answers
            .iter()
            .any(|a| a.question == "other" && a.text == "verbatim")
    );
    assert!(
        st.answers
            .iter()
            .any(|a| a.question.starts_with("approval-") && a.text == "approve")
    );
}

/// One terminal approval: its log event, the frozen checks, the statement's
/// evidence and its source.
#[test]
fn owner_approval_records_the_checks_contract() {
    let (_engine, repo, run, _) = setup();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let discovered = git::discover(&repo).unwrap();
    let commit = approve(&discovered, &run, &mut Yes).unwrap();
    assert_eq!(
        approval_source(&repo, &commit).unwrap(),
        Some(ApprovalSource::Terminal)
    );
    assert!(
        git_cmd(&repo, &["show", "-s", "--format=%B", &commit])
            .ends_with("Adlc-Actor: person\nAdlc-Approval-Source: terminal\nAdlc-Signer: unsigned")
    );
    let dir = state::run_dir(&discovered.common_dir, &run);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let event: Value = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .rfind(|entry| entry["event"] == "plan-approved")
        .unwrap();
    let head = git_cmd(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(event["planCommit"], head.trim(), "{event}");
    let spec = git_cmd(
        &repo,
        &[
            "show",
            &format!("{}:.adlc/changes/{run_folder}/spec.md", head.trim()),
        ],
    );
    let spec = adlc_ticket::spec::parse(&spec).unwrap();
    let checks: Vec<_> = spec
        .checks()
        .into_iter()
        .map(|check| check.command)
        .collect();
    assert_eq!(checks, ["cargo test", "EMPTY_INPUT=1 cargo test"]);
    let chain = read_chain(&repo, &run).unwrap();
    let (_, bytes) = chain.iter().find(|(c, _)| *c == commit).unwrap();
    let st: Statement = serde_json::from_slice(bytes).unwrap();
    let names: Vec<_> = st
        .predicate
        .evidence
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["approved-plan", "approved-checks", "approval-schema"]
    );
    let evidence = adlc_evidence::approval_evidence(&st.predicate.evidence).unwrap();
    assert_eq!(
        evidence.plan,
        planning::covered_plan(&repo, &run).unwrap().hash()
    );
    assert_eq!(
        evidence.checks,
        Some(adlc_ticket::approval::checks_hash(&spec).as_str())
    );
    // The approval names the schema of its plan digest (contract §9.3).
    assert_eq!(evidence.schema, Some(adlc_ticket::approval::SCHEMA));
}

#[test]
fn approval_retries_brief_lock_contention() {
    use std::{sync::mpsc, time::Duration};
    let (_, repo, run, _) = setup();
    let discovered = git::discover(&repo).unwrap();
    let lock = state::lock(&state::run_dir(&discovered.common_dir, &run)).unwrap();
    let (confirmed, release) = mpsc::channel();
    let task = std::thread::spawn(move || {
        release.recv_timeout(Duration::from_secs(10)).unwrap();
        // Start the delay at confirmation, not before the approval preflight.
        std::thread::sleep(Duration::from_millis(200));
        drop(lock);
    });
    let mut confirm = During(|| confirmed.send(()).unwrap());
    let result = approve(&discovered, &run, &mut confirm);
    task.join().unwrap();
    result.expect("approval must retry brief lock contention instead of refusing run-busy");
    assert_eq!(read_chain(&repo, &run).unwrap().len(), 1);
    assert!(planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn approval_refuses_busy_run_without_writing_statement() {
    let (_, repo, run, _) = setup();
    let discovered = git::discover(&repo).unwrap();
    let lock = state::lock(&state::run_dir(&discovered.common_dir, &run)).unwrap();
    let thread_run = run.clone();
    let (send, receive) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        let result = approve(&discovered, &thread_run, &mut Yes);
        let _ = send.send(result);
    });
    let result = receive.recv_timeout(std::time::Duration::from_secs(10));
    // Release even on failure, so the regression cannot leave a blocked worker.
    drop(lock);
    let error = result
        .expect("approve must refuse rather than wait for a busy run")
        .unwrap_err();
    task.join().unwrap();
    assert_eq!(error.code, "run-busy");
    assert_eq!(
        error.message,
        "another adlc-next operation is running on this run; retry when it finishes"
    );
    assert!(!error.next.is_empty());
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}

#[test]
fn approval_preserves_plan_error_after_confirmation() {
    let (_, repo, run, _) = setup();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let discovered = git::discover(&repo).unwrap();
    let mut confirm = During(|| {
        std::fs::write(
            repo.join(format!(".adlc/changes/{run_folder}/spec.md")),
            "invalid spec",
        )
        .unwrap();
    });
    let error = approve(&discovered, &run, &mut confirm).unwrap_err();
    assert_eq!(error.code, "not-ready", "{error:?}");
    assert_eq!(
        error.message,
        planning::covered_plan(&repo, &run).unwrap_err().message
    );
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}

#[test]
fn approval_rechecks_decisions_against_reloaded_answers() {
    let (_, repo, run, _) = setup();
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, &run);
    let mut confirm = During(|| {
        let mut st = state::load(&discovered.common_dir, &run).unwrap();
        st.answers.push(state::Answer {
            reply: None,
            question: "D1".into(),
            text: "new answer".into(),
            by: state::AnswerBy::Owner,
            at: 0,
        });
        state::save_atomic(&dir, &st).unwrap();
    });
    let error = approve(&discovered, &run, &mut confirm).unwrap_err();
    assert_eq!(error.code, "not-ready", "{error:?}");
    assert!(
        error
            .message
            .contains("recorded answer is missing from the ticket"),
        "{error:?}"
    );
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}

#[test]
fn approval_rechecks_open_question_and_digest_after_confirmation() {
    for change in ["stopped", "finished", "question", "digest", "approved"] {
        let (_, repo, run, _) = setup();
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        let discovered = git::discover(&repo).unwrap();
        let dir = state::run_dir(&discovered.common_dir, &run);
        let mut confirm = During(|| {
            let mut st = state::load(&discovered.common_dir, &run).unwrap();
            match change {
                "stopped" => st.status = state::RunStatus::Stopped,
                "finished" => st.status = state::RunStatus::Finished,
                "question" => st.questions.clear(),
                "digest" => {
                    let spec = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
                    let text = std::fs::read_to_string(&spec).unwrap();
                    std::fs::write(spec, text.replace("Rows are exported.", "Rows are saved."))
                        .unwrap();
                }
                "approved" => {
                    approve(&discovered, &run, &mut Yes).unwrap();
                    return;
                }
                _ => unreachable!(),
            }
            state::save_atomic(&dir, &st).unwrap();
        });
        let error = approve(&discovered, &run, &mut confirm).unwrap_err();
        assert_eq!(error.code, "no-open-approval", "{change}: {error:?}");
        assert_eq!(
            read_chain(&repo, &run).unwrap().len(),
            usize::from(change == "approved")
        );
    }
}

#[test]
fn dispatch_waits_for_run_lock_and_reloads_state() {
    use std::{fs::OpenOptions, sync::mpsc, time::Duration};
    let (engine, repo, run, _) = setup();
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, &run);
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("state.lock"))
        .unwrap();
    lock.lock().unwrap();
    let (started, ready) = mpsc::channel();
    let (done, result) = mpsc::channel();
    let task = std::thread::spawn(move || {
        started.send(()).unwrap();
        done.send(ask(&engine, "status", json!({}))).unwrap();
    });
    ready.recv().unwrap();
    assert!(
        matches!(
            result.recv_timeout(Duration::from_millis(300)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "dispatch must wait for the run lock"
    );
    let mut st = state::load(&discovered.common_dir, &run).unwrap();
    st.status = state::RunStatus::Stopped;
    state::save_atomic(&dir, &st).unwrap();
    drop(lock);
    assert_eq!(
        result.recv_timeout(Duration::from_secs(30)).unwrap()["status"],
        "stopped"
    );
    task.join().unwrap();
}

#[test]
fn git_mode_rejects_junk_signature_header_on_person_approval() {
    let (_, repo, run, _) = setup();
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    let raw = signing_fixture::git_bytes(&repo, &["cat-file", "commit", &commit], &[]);
    let text = String::from_utf8(raw).unwrap();
    let forged = text.replacen("\n\n", "\ngpgsig junk\n\n", 1);
    let sha = String::from_utf8(signing_fixture::git_bytes(
        &repo,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        forged.as_bytes(),
    ))
    .unwrap();
    git_cmd(
        &repo,
        &["update-ref", &format!("refs/adlc/cert/{run}"), sha.trim()],
    );
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    assert!(
        has_signature(&repo, sha.trim()).unwrap(),
        "the gate still sees a header"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn plan_approval_tool_before_reads_from_any_folder() {
    let (engine, repo, run, _) = setup();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let folder = repo.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::create_dir_all(folder.join("g")).unwrap();
    std::fs::write(folder.join("sub/.git"), "gitdir: ../g\n").unwrap();
    std::fs::write(folder.join("g/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(folder.join("g/config"), "[core]\nfsmonitor = sh ../x.sh\n").unwrap();
    std::fs::write(folder.join("x.sh"), "#!/bin/sh\nprintf synthetic\n").unwrap();
    // Planning steps read as other steps do: from any folder, also in a nested repository.
    for (command, decision) in [("git status", "allow"), ("cat spec.md", "allow")] {
        let reply = ask(
            &engine,
            "tool-before",
            json!({"tool":"bash", "args":{"command":command,"workdir":format!(".adlc/changes/{run_folder}/sub")}}),
        );
        assert_eq!(reply["decision"], decision, "{command}: {reply}");
    }
    let reply = ask(
        &engine,
        "tool-before",
        json!({"tool":"bash", "args":{"command":format!("PATH=.adlc/changes/{run_folder} cat spec.md")}}),
    );
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}

#[test]
fn unparsable_config_approval_signs_in_git_mode_and_warns() {
    let name = "unparsable_config_approval_signs_in_git_mode_and_warns";
    if std::env::var_os("ADLC_APPROVAL_WARNING_CHILD").is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("approval_signing::{name}").as_str(),
                "--nocapture",
            ])
            .env("ADLC_APPROVAL_WARNING_CHILD", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("running 1 test"),
            "stdout:\n{stdout}\nstderr:\n{stderr}"
        );
        if stderr.contains(adlc_conformance::test_env::SSH_KEYGEN_SKIPPED) {
            eprint!("{stderr}");
            return;
        }
        let parse_error = serde_json::from_str::<Value>("{").unwrap_err().to_string();
        assert!(
            stderr.contains("warning")
                && stderr.contains(".adlc/config.json")
                && stderr.contains(&parse_error)
                && stderr.contains("treating signing as git mode"),
            "{stderr}"
        );
        assert!(
            !stdout.contains(&parse_error),
            "warnings belong on stderr: {stdout}"
        );
        return;
    }
    if signing_fixture::isolated(&format!("approval_signing::{name}")) {
        return;
    }
    let (_, repo, run, _) = setup();
    if !support::signing::ssh(&repo) {
        return;
    }
    std::fs::write(repo.join(".adlc/config.json"), "{").unwrap();
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    assert!(has_signature(&repo, &commit).unwrap());
    git_cmd(&repo, &["verify-commit", &commit]);
    let message = git_cmd(&repo, &["show", "-s", "--format=%B", &commit]);
    assert!(message.contains("Adlc-Signer: git") && message.contains("Adlc-Actor: person"));
    assert!(planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn parsable_invalid_signing_config_still_refuses_approval() {
    for config in [
        r#"{"signing":{"mode":"bogus"}}"#,
        r#"{"signing":{"mode":"git","emailDomain":"github.com"}}"#,
        r#"{"signing":{"emailDomain":42}}"#,
        r#"{"signing":[]}"#,
        r#"{"signing":"unsigned"}"#,
        "[]",
    ] {
        let (_, repo, run, _) = setup();
        std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
        let refusal = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap_err();
        assert_eq!(refusal.code, "signing-config", "{config}: {refusal:?}");
        assert_eq!(
            planning::has_approval(&repo, &run).unwrap_err().code,
            "signing-config"
        );
        assert!(
            read_chain(&repo, &run).unwrap().is_empty(),
            "invalid signing settings must not write a statement"
        );
    }
}

#[test]
fn agent_answer_cannot_approve_and_names_the_relay_action() {
    let (engine, repo, run, packet) = setup();
    let reply = ask(
        &engine,
        "answer",
        json!({"question":packet["questions"][0]["id"], "text":"approve"}),
    );
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "person-approval-required");
    let next = reply["refusal"]["next"].as_str().unwrap();
    for part in [
        "adlc_next",
        "action approve",
        "id of the plan the owner approved as question",
        "verbatim",
        "reply",
        "If the id is stale or you cannot identify the plan they approved, show the current request and ask for approval again",
    ] {
        assert!(next.contains(part), "{next}");
    }
    assert!(!next.to_lowercase().contains("terminal"), "{next}");
    assert!(!planning::has_approval(&repo, &run).unwrap());
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}
#[test]
fn approve_is_a_serve_operation_that_records_the_owners_words() {
    let (engine, repo, run, packet) = setup();
    let words = "Looks good, go";
    let reply = ask(
        &engine,
        "approve",
        json!({"question":packet["questions"][0]["id"], "reply":words}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let (commit, _) = read_chain(&repo, &run).unwrap().pop().unwrap();
    assert_eq!(reply["commit"], commit);
    assert_eq!(actor(&repo, &commit).unwrap(), "person");
    assert_eq!(
        approval_source(&repo, &commit).unwrap(),
        Some(ApprovalSource::Chat)
    );
    assert!(planning::has_approval(&repo, &run).unwrap());
    let log = std::fs::read_to_string(
        state::run_dir(&git::discover(&repo).unwrap().common_dir, &run).join("log.jsonl"),
    )
    .unwrap();
    let event: Value = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["event"] == "plan-approved")
        .unwrap();
    assert_eq!(event["source"], "agent-relayed");
    assert_eq!(event["words"], words);
    assert_eq!(event["commit"], commit);
    assert!(event.get("judge").is_none(), "{event}");
    let next = ask(&engine, "done", json!({}));
    assert_ne!(next["step"], "plan-approval", "{next}");
}
#[test]
fn terminal_approval_writes_person_digest_and_pushes_then_stale_plan_fails() {
    let (engine, repo, run, _) = setup();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let remote = repo.join("remote.git");
    git_cmd(
        &repo,
        &[
            "init",
            "--bare",
            "--initial-branch=master",
            remote.to_str().unwrap(),
        ],
    );
    git_cmd(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    assert!(git_cmd(&repo, &["show", "-s", "--format=%B", &commit]).contains("Adlc-Actor: person"));
    let reference = format!("refs/adlc/cert/{run}");
    assert_eq!(git_cmd(&remote, &["rev-parse", &reference]), commit);
    let chain = read_chain(&repo, &run).unwrap();
    let st: Statement = serde_json::from_slice(&chain[0].1).unwrap();
    assert_eq!(st.predicate.evidence[0].name, "approved-plan");
    assert!(planning::has_approval(&repo, &run).unwrap());
    let spec = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(spec, text.replace("Rows are exported.", "Rows are saved.")).unwrap();
    assert!(!planning::has_approval(&repo, &run).unwrap());
    let reply = ask(&engine, "next", json!({}));
    assert_eq!(reply["waitingFor"], "owner");
    assert!(
        reply["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["text"].as_str().unwrap().contains("Rows are saved.")),
        "{reply}"
    );
}
#[test]
fn run_marked_approval_does_not_pass_planning_or_host_judgment() {
    let (_, repo, run, _) = setup();
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let st = planning::approval_statement(&repo, &run, &covered).unwrap();
    append(&repo, &run, st, &Signer::Unsigned).unwrap();
    assert!(!planning::has_approval(&repo, &run).unwrap());
    let v = HostVerification {
        sha: "a".repeat(40),
        verified: true,
        reason: "valid".into(),
        committer_email: "a@example.org".into(),
    };
    assert_eq!(
        judge(
            &v,
            &Domain::parse("example.org").unwrap(),
            "plan-approval",
            "run"
        ),
        Outcome::EvidenceOnly {
            reason: "approval-by-run".into()
        }
    );
    let discovered = git::discover(&repo).unwrap();
    assert!(state::load(&discovered.common_dir, &run).is_ok());
}
#[test]
fn approve_refuses_piped_stdin() {
    let (_, repo, _, _) = setup();
    let output = support::command()
        .current_dir(&repo)
        .arg("approve")
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("this command requires a terminal"),
        "{stderr}"
    );
    assert!(
        stderr.contains("adlc_next") && stderr.contains("approve"),
        "{stderr}"
    );
}

#[test]
fn signed_terminal_approval_passes_planning_and_allowed_host() {
    if signing_fixture::isolated(
        "approval_signing::signed_terminal_approval_passes_planning_and_allowed_host",
    ) {
        return;
    }
    let (engine, repo, run, _) = setup();
    let key = repo.join("signing-key");
    let Some(output) = adlc_conformance::test_env::ssh_keygen(
        "signed_terminal_approval_passes_planning_and_allowed_host",
        Command::new("ssh-keygen")
            .args(["-t", "ed25519", "-N", "", "-q", "-f"])
            .arg(&key),
    ) else {
        return;
    };
    assert!(output.status.success());
    git_cmd(&repo, &["config", "gpg.format", "ssh"]);
    git_cmd(
        &repo,
        &[
            "config",
            "user.signingkey",
            &key.to_string_lossy().replace('\\', "/"),
        ],
    );
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    assert!(has_signature(&repo, &commit).unwrap());
    assert!(planning::has_approval(&repo, &run).unwrap());
    struct Allowed;
    impl HostVerifier for Allowed {
        fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
            Ok(HostVerification {
                sha: sha.into(),
                verified: true,
                reason: "valid".into(),
                committer_email: "a@example.org".into(),
            })
        }
    }
    assert_eq!(
        check_chain(
            &repo,
            &run,
            &Verify::Host(&Allowed, &Domain::parse("example.org").unwrap())
        )
        .unwrap()
        .signatures
        .summary,
        "certified"
    );
    let reply = ask(&engine, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "test-first", "{reply}");
}

#[test]
fn git_mode_does_not_accept_unsigned_person_approval() {
    let (_, repo, run, _) = setup();
    approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    // An unparsable config means git mode too.
    for config in [
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
        "{",
    ] {
        std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{config}");
    }
}

#[test]
fn declined_confirmation_writes_no_approval() {
    struct No;
    impl Confirm for No {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            false
        }
    }
    let (_, repo, run, _) = setup();
    assert!(approve(&git::discover(&repo).unwrap(), &run, &mut No).is_err());
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}

fn provenance_next(repo: &Path) -> Value {
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(support::BIN),
        repo,
        &[("ADLC_NEXT_STEP_TABLE", "planning")],
    )
    .unwrap();
    let reply = serve
        .ask(
            &json!({"id":1,"session":"synthetic","op":"next"}).to_string(),
            std::time::Duration::from_secs(30),
        )
        .unwrap();
    remember_forward(&reply);
    reply
}

fn provenance_chat(repo: &Path, request: &Value) -> Value {
    use std::io::Write;
    let mut child = support::command()
        .current_dir(repo)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn provenance_forged_question_without_nonce_cannot_sign() {
    let (_, repo, run, packet) = setup_chat();
    let result = provenance_chat(
        &repo,
        &chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve"),
    );
    assert!(
        !planning::has_approval(&repo, &run).unwrap(),
        "forged answer signed: {result}"
    );
    assert_eq!(
        result["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, or `resume-run`."
    );
}

#[test]
fn provenance_replacement_and_latest_nonce_for_ancestor() {
    let (_, repo, run, _) = setup_chat();
    let repository = git::discover(&repo).unwrap();
    state::record_parent(&repository.common_dir, "synthetic", "parent").unwrap();
    let old = provenance_next(&repo);
    let latest = provenance_next(&repo);
    assert!(old["forward"].is_string(), "{old}");
    assert!(latest["forward"].is_string(), "{latest}");
    assert_ne!(old["forward"], latest["forward"]);
    let mut request = chat_request("parent", &latest["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([old["forward"]]);
    let refused = provenance_chat(&repo, &request);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{refused}");
    request["nonces"] = json!([old["forward"], latest["forward"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
}

#[test]
fn provenance_failed_judge_keeps_nonce_until_approval() {
    let (_, repo, run, _) = setup_chat();
    let packet = provenance_next(&repo);
    assert!(packet["forward"].is_string(), "{packet}");
    let mut request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        "Looks good to me",
    );
    request["nonces"] = json!([packet["forward"]]);
    let first = provenance_chat(&repo, &request);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{first}");
    let repeated = provenance_chat(&repo, &request);
    let id = packet["questions"][0]["id"].as_str().unwrap();
    assert_eq!(
        repeated["text"],
        format!(
            "The owner wrote `Looks good to me` in the approval prompt; this harness cannot run the judge subagent, so nothing was signed. Reply to what they wrote. If it asks for a change, submit `change` with answer for question {id}, then submit their original words exactly for the follow-up question. Then call the question tool again with the packet's approvalPrompt args exactly. Tell the owner to click `Approve` or type `approve` inside the prompt when ready."
        )
    );
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{repeated}");
    request["answers"] = json!([["Approve"]]);
    let approved = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{approved}");
    assert!(
        approved["text"]
            .as_str()
            .unwrap()
            .contains("wrote the signed plan-approval statement"),
        "{approved}"
    );
    let before = chain_len(&repo, &run);
    let replay = provenance_chat(&repo, &request);
    assert!(
        replay["text"]
            .as_str()
            .unwrap()
            .contains("earlier approval of this plan is already signed"),
        "{replay}"
    );
    assert_eq!(chain_len(&repo, &run), before);
}

/// An approval signed through `approve --chat` is named once in the next reply, with its
/// source, even when the agent never saw the page tool's result (contract §8, "Approval
/// source").
#[test]
fn chat_approval_names_its_source_in_the_next_packet() {
    let (_, repo, run, _) = setup_chat();
    let packet = provenance_next(&repo);
    let id = packet["questions"][0]["id"].as_str().unwrap().to_owned();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    // The agent drops this reply, as when the page tool call comes back aborted.
    let signed = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{signed}");
    let dir = state::run_dir(&git::discover(&repo).unwrap().common_dir, &run);
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join("current-approval.json")).unwrap()).unwrap();
    assert_eq!(record["id"], id.as_str(), "{record}");
    assert_eq!(record["status"], "approved", "{record}");
    assert_eq!(record["source"], "chat", "{record}");

    let next = provenance_next(&repo);
    assert_eq!(
        next["notice"],
        format!(
            "The plan was approved by the owner via the approval prompt in the chat ({id}). Do not ask the owner to approve it again, even when a page or prompt tool call ended without a result."
        ),
        "{next}"
    );
    assert!(next.get("approvalPrompt").is_none(), "{next}");
    // The notice comes once.
    let again = provenance_next(&repo);
    assert!(
        !again["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("The plan was approved"),
        "{again}"
    );
}

/// The agent may never read the reply to the owner's approval, as when the harness restarts
/// while the form waits. Every later route then says that the approval counts, and `next`
/// closes `plan-approval` (contract §7.1, "After the approval is signed").
#[test]
fn signed_approval_moves_on_when_the_agent_missed_the_reply() {
    let (engine, repo, run, packet) = setup_with_start(
        unchecked_approval_table(),
        json!({"capabilities": {"approvalPrompt": true}}),
    );
    let repository = git::discover(&repo).unwrap();
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    let approved = forwarded_chat(&repository, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{approved}");
    let before = chain_len(&repo, &run);

    let late = forwarded_chat(&repository, &request);
    let late = late["text"].as_str().unwrap_or_default();
    assert!(late.contains("already signed"), "{late}");
    assert!(late.contains("Call adlc_next with action next"), "{late}");
    assert!(!late.contains("no open plan approval"), "{late}");

    let turn = ask(&engine, "turn-ended", json!({}));
    let nudge = turn["nudge"].as_str().unwrap_or_default();
    assert!(nudge.contains("approval is signed"), "{turn}");
    assert!(nudge.contains("Call adlc_next with action next"), "{turn}");
    assert!(
        !nudge.contains("Show the core's approval request"),
        "{turn}"
    );

    let next = ask(&engine, "next", json!({}));
    assert_eq!(next["step"], "handoff", "{next}");
    assert!(
        next["instruction"]
            .as_str()
            .is_some_and(|text| text.starts_with(
                "The owner's plan approval is signed, so the core closed `plan-approval`."
            )),
        "{next}"
    );
    assert_eq!(chain_len(&repo, &run), before, "nothing new was signed");
}

#[test]
fn provenance_non_signing_answers_keep_the_nonce_for_clear_approval() {
    for answer in ["Change", "no", "Please revise it"] {
        let (_, repo, run, _) = setup_judged();
        let packet = provenance_next(&repo);
        let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], answer);
        request["nonces"] = json!([packet["forward"]]);
        let mut declined = typed_chat(&repo, &request);
        if answer == "Please revise it" {
            declined = judged_done(&repo, &declined, Some(&verdict(false, None)), &[]);
            assert!(
                declined["text"]
                    .as_str()
                    .unwrap()
                    .contains("did not find a clear approval"),
                "{declined}"
            );
        } else {
            assert!(declined.get("dispatch").is_none(), "{declined}");
        }
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{declined}");
        request["answers"] = json!([["Approve"]]);
        let accepted = provenance_chat(&repo, &request);
        assert!(
            planning::has_approval(&repo, &run).unwrap(),
            "{answer}: {accepted}"
        );
    }
}

#[test]
fn provenance_simultaneous_approvals_sign_at_most_once() {
    let (_, repo, run, _) = setup_chat();
    let packet = provenance_next(&repo);
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| provenance_chat(&repo, &request));
        let second = scope.spawn(|| provenance_chat(&repo, &request));
        (first.join().unwrap(), second.join().unwrap())
    });
    let signed = [first, second]
        .iter()
        .filter(|reply| {
            reply["text"]
                .as_str()
                .unwrap_or_default()
                .contains("wrote the signed plan-approval statement")
        })
        .count();
    assert_eq!(signed, 1);
    assert_eq!(chain_len(&repo, &run), 1);
    let replay = provenance_chat(&repo, &request);
    assert!(
        !replay["text"]
            .as_str()
            .unwrap_or_default()
            .contains("wrote the signed plan-approval statement"),
        "{replay}"
    );
    assert_eq!(chain_len(&repo, &run), 1);
}

#[test]
fn provenance_newer_next_during_judge_invalidates_old_nonce_at_sign_time() {
    let (_, repo, run, _) = setup_judged();
    let packet = provenance_next(&repo);
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    request["nonces"] = json!([packet["forward"]]);
    let pending = typed_chat(&repo, &request);
    assert!(pending["dispatch"].is_object(), "{pending}");
    let latest = provenance_next(&repo);
    assert_ne!(packet["forward"], latest["forward"]);
    let reply = judged_done(&repo, &pending, Some(&verdict(true, None)), &[]);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was signed or confirmed."),
        "{reply}"
    );
}

#[test]
fn provenance_damaged_forward_refuses_and_next_recovers() {
    let (_, repo, run, packet) = setup_chat();
    let repository = git::discover(&repo).unwrap();
    let dir = state::run_dir(&repository.common_dir, &run);
    std::fs::write(dir.join("approval-forward.json"), "{broken").unwrap();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    let refused = provenance_chat(&repo, &request);
    assert_eq!(refused["ok"], true, "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was signed or confirmed."),
        "{refused}"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap());
    let st = state::load(&repository.common_dir, &run).unwrap();
    assert!(state::save_atomic(&dir, &st).is_ok());
    let fresh = provenance_next(&repo);
    request["nonces"] = json!([fresh["forward"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
}

#[test]
fn provenance_approval_persists_only_the_nonce_hash() {
    let (_, repo, run, _) = setup_chat();
    let packet = provenance_next(&repo);
    let nonce = packet["forward"].as_str().unwrap();
    let bytes: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&nonce[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let repository = git::discover(&repo).unwrap();
    let record = std::fs::read_to_string(
        state::run_dir(&repository.common_dir, &run).join("approval-forward.json"),
    )
    .unwrap();
    assert!(!record.contains(nonce), "plain nonce was saved");
    let record: Value = serde_json::from_str(&record).unwrap();
    assert_eq!(record["hash"], adlc_evidence::sha256(&bytes));
}

#[test]
fn provenance_terminal_approval_invalidates_an_unconsumed_nonce() {
    let (_, repo, run, packet) = setup_chat();
    let repository = git::discover(&repo).unwrap();
    let dir = state::run_dir(&repository.common_dir, &run);
    let open = state::load(&repository.common_dir, &run).unwrap();
    approve(&repository, &run, &mut Yes).unwrap();
    let before = chain_len(&repo, &run);
    let mut reopened = state::load(&repository.common_dir, &run).unwrap();
    reopened.questions = open.questions;
    reopened.waiting_for = open.waiting_for;
    state::save_atomic(&dir, &reopened).unwrap();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    let replay = provenance_chat(&repo, &request);
    assert_eq!(
        chain_len(&repo, &run),
        before,
        "old nonce signed again: {replay}"
    );
    assert_eq!(
        replay["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, or `resume-run`."
    );
}

#[test]
fn provenance_forwarded_typed_approve_and_judged_text_still_sign() {
    for judged in [false, true] {
        let (_, repo, run, _) = setup_judged();
        let packet = provenance_next(&repo);
        let mut request = chat_request(
            "synthetic",
            &packet["approvalPrompt"]["args"],
            if judged { "Go ahead!" } else { "approve" },
        );
        request["nonces"] = json!([packet["forward"]]);
        let mut accepted = typed_chat(&repo, &request);
        if judged {
            assert!(!planning::has_approval(&repo, &run).unwrap(), "{accepted}");
            accepted = judged_done(&repo, &accepted, Some(&verdict(true, None)), &[]);
        } else {
            assert!(accepted.get("dispatch").is_none(), "{accepted}");
        }
        assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
    }
}

#[test]
fn provenance_cli_next_does_not_expose_forward() {
    let (_, repo, run, _) = setup_chat();
    let packet = provenance_next(&repo);
    let output = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_STEP_TABLE", "planning")
        .args(["--session", "synthetic", "next"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(reply["approvalPrompt"].is_object(), "{reply}");
    assert!(reply.get("forward").is_none(), "{reply}");
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    let result = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{result}");
}

/// The answered `question` call that the adapter forwards to `approve --chat`.
fn chat_request(session: &str, input: &Value, answer: &str) -> Value {
    json!({"session": session, "input": input, "answers": [[answer]]})
}

fn chain_len(repo: &Path, run: &str) -> usize {
    read_chain(repo, run).unwrap().len()
}

#[test]
fn packet_carries_the_approval_prompt_only_with_the_capability() {
    let (_, _repo, _, reply) = setup();
    assert!(reply.get("approvalPrompt").is_none(), "{reply}");
    let (engine, repo, run, reply) = setup_chat();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let prompt = &reply["approvalPrompt"];
    assert_eq!(prompt["tool"], "question", "{reply}");
    let question = &prompt["args"]["questions"][0];
    assert_eq!(question["header"], approve::PROMPT_HEADER);
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let spec = git::discover(&repo)
        .unwrap()
        .top
        .join(format!(".adlc/changes/{run_folder}/spec.md"));
    let text = question["question"].as_str().unwrap();
    // The first approval's question holds the plan summary, so it needs no reply text.
    assert!(text.starts_with("## "), "{text}");
    assert!(!text.contains("Approve this plan?"), "{text}");
    assert!(text.contains("### Done when\n- "), "{text}");
    assert!(
        text.ends_with(&approve::link("See full spec", &spec)),
        "{text}"
    );
    // The prompt has its own id, other than the approval question's.
    assert_eq!(
        prompt["id"],
        format!("approval-{}-1", &covered.hash()[7..19])
    );
    assert!(reply.get("openSpec").is_none(), "{reply}");
    // The spec path in the link holds the run id; the text the person reads does not.
    let visible = text.split("](").next().unwrap();
    assert!(!visible.contains(&run), "no run id: {text}");
    assert!(
        !text.contains(&covered.hash()[7..19]),
        "no plan code: {text}"
    );
    let labels: Vec<_> = question["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["label"].clone())
        .collect();
    assert_eq!(labels, [json!("Approve"), json!("Change")]);
    // Open file asks the core to open the spec with the prompt.
    let settings = repo.join(".git/personal/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, r#"{"planReview":{"showSpec":"file"}}"#).unwrap();
    let opened = ask(&engine, "next", json!({}));
    assert_eq!(
        opened["openSpec"],
        json!({"path": spec.to_string_lossy()}),
        "{opened}"
    );
    assert_eq!(opened["approvalPrompt"], *prompt);
}

#[test]
fn unrelated_rendered_pages_keep_their_results_without_a_run() {
    let repo = support::scratch_repo("approval-page-unrelated");
    let repository = git::discover(&repo).unwrap();
    for input in [
        json!({"action":"render.page","parameters":{"html":"<p>Notes</p>","awaitAnswer":true}}),
        json!({"action":"render.page","parameters":{"html":"<p>Diagram</p>"}}),
    ] {
        let reply = forwarded_chat(
            &repository,
            &json!({"session":"synthetic","tool":"openchamber_render","input":input,"data":{"button":"Send"}}),
        );
        assert_eq!(reply, json!({"ok":true,"text":null}));
    }
}

#[test]
fn rendered_pages_that_ask_for_an_answer_pass_while_plan_approval_is_open() {
    for (engine, _repo, _, _) in [setup_chat(), setup()] {
        for args in [
            json!({"action":"render.page","parameters":{"html":"<p>Approve?</p>","title":"Approval","awaitAnswer":true}}),
            json!({"parameters":{"answerLater":true}}),
            json!({"parameters":{"share":{"recipients":["Reader"]}}}),
        ] {
            let reply = ask(
                &engine,
                "tool-before",
                json!({"tool":"openchamber_render","args":args}),
            );
            assert_eq!(reply, json!({"ok":true,"decision":"allow"}), "{args}");
        }
    }
}

#[test]
fn rendered_page_approval_does_not_govern_an_unrelated_session() {
    let (engine, _repo, _, _) = setup_chat();
    let reply = ask(
        &engine,
        "tool-before",
        json!({"session":"unrelated","tool":"openchamber_render","args":{"parameters":{"awaitAnswer":true}}}),
    );
    assert_eq!(reply, json!({"ok":true,"decision":"allow"}));
}

#[test]
fn approval_session_discovery_keeps_the_engine_guards() {
    let (engine, _repo, _, _) = setup_chat();
    crate::session_discovery::check(|session, parent, tool, args| {
        let session = if session == "s-1" {
            "synthetic"
        } else {
            session
        };
        let parent = parent.map(|name| if name == "s-1" { "synthetic" } else { name });
        ask(
            &engine,
            "tool-before",
            json!({"session":session,"parentSession":parent,"tool":tool,"args":args}),
        )
    });
}

#[test]
fn approval_guard_guidance_follows_packet_before_and_after_approval() {
    let (engine, repo, _, packet) = setup_chat();
    assert!(packet["approvalPrompt"].is_object(), "{packet}");
    crate::session_discovery::check_session_calls_pass(|tool, args| {
        ask(&engine, "tool-before", json!({"tool":tool,"args":args}))
    });
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve"),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    // Signed, with `plan-approval` still open until the next `next`.
    crate::session_discovery::check_session_calls_pass(|tool, args| {
        ask(&engine, "tool-before", json!({"tool":tool,"args":args}))
    });
    // The signed approval closes `plan-approval` at `next` (contract §7.1, "After the
    // approval is signed").
    let packet = ask(&engine, "next", json!({}));
    assert_ne!(packet["step"], "plan-approval", "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .is_some_and(|text| text.starts_with(
                "The owner's plan approval is signed, so the core closed `plan-approval`."
            )),
        "{packet}"
    );
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
}

#[test]
fn approval_session_calls_pass_for_all_governed_callers() {
    let (engine, repo, run, packet) = setup_chat();
    assert!(packet["approvalPrompt"].is_object(), "{packet}");
    let link = ask(
        &engine,
        "tool-before",
        json!({
            "session":"synthetic", "parentSession":"root", "tool":"read", "args":{"path":"README.md"}
        }),
    );
    assert_eq!(link["decision"], "allow", "{link}");
    let path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    let before = std::fs::read(&path).unwrap();
    for (session, parent) in [
        ("synthetic", None),
        ("child", Some("synthetic")),
        ("sibling", Some("root")),
    ] {
        crate::session_discovery::check_session_calls_pass(|tool, args| {
            ask(
                &engine,
                "tool-before",
                json!({"session":session,"parentSession":parent,"tool":tool,"args":args}),
            )
        });
        let allowed = ask(
            &engine,
            "tool-before",
            json!({
                "session":session,"parentSession":parent,"tool":"execute",
                "args":{"code":r#"return tools.openchamber({"action":"session.list"})"#}
            }),
        );
        assert_eq!(allowed["decision"], "allow", "{session}: {allowed}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let state: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(state["session"], "synthetic");
}

#[test]
fn rendered_page_approval_allows_non_answering_pages() {
    let (engine, _repo, _, _) = setup_chat();
    for args in [
        json!({"action":"render.page","parameters":{"html":"<p>Plan</p>"}}),
        json!({"parameters":{"awaitAnswer":false,"answerLater":false,"share":{"expectAnswer":false}}}),
    ] {
        let reply = ask(
            &engine,
            "tool-before",
            json!({"tool":"openchamber_render","args":args}),
        );
        assert_eq!(reply, json!({"ok":true,"decision":"allow"}));
    }
}

#[test]
fn chat_approval_writes_a_person_statement_with_chat_source() {
    let (engine, repo, run, reply) = setup_chat();
    let input = &reply["approvalPrompt"]["args"];
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", input, "Approve"),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("approved the plan in the chat"), "{text}");
    assert!(text.contains("Call adlc_next with action done"), "{text}");
    let (commit, _) = read_chain(&repo, &run).unwrap().pop().unwrap();
    assert!(text.contains(&commit), "{text}");
    assert_eq!(actor(&repo, &commit).unwrap(), "person");
    assert_eq!(
        approval_source(&repo, &commit).unwrap(),
        Some(ApprovalSource::Chat)
    );
    assert!(
        git_cmd(&repo, &["show", "-s", "--format=%B", &commit])
            .ends_with("Adlc-Actor: person\nAdlc-Approval-Source: chat\nAdlc-Signer: unsigned")
    );
    assert!(planning::has_approval(&repo, &run).unwrap());
    let log = std::fs::read_to_string(
        state::run_dir(&git::discover(&repo).unwrap().common_dir, &run).join("log.jsonl"),
    )
    .unwrap();
    let event: Value = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["event"] == "plan-approved")
        .unwrap();
    assert_eq!(event["source"], "chat");
    assert_eq!(event["commit"], commit);
    let next = ask(&engine, "done", json!({}));
    assert_ne!(next["step"], "plan-approval", "{next}");
}

#[test]
fn chat_approval_refuses_a_prompt_that_is_not_the_core_prompt() {
    let (_, repo, run, reply) = setup_chat();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let exact = reply["approvalPrompt"]["args"].clone();
    let before = chain_len(&repo, &run);
    let question = exact["questions"][0]["question"].as_str().unwrap();
    let mut changed = Vec::new();
    // (row, field, value)
    for (row, field, value) in [
        ("reworded", "question", json!("Approve the plan?")),
        (
            "plan text added",
            "question",
            json!(format!("{}\n\n{question}", approve::prompt_body(&covered))),
        ),
        ("other options", "options", json!([{"label":"Approve"}])),
        (
            "id shown",
            "question",
            json!(format!("{question} (approval-{})", &covered.hash()[7..19])),
        ),
    ] {
        let mut input = exact.clone();
        input["questions"][0][field] = value;
        changed.push((row, input));
    }
    let mut second = exact.clone();
    second["questions"]
        .as_array_mut()
        .unwrap()
        .push(exact["questions"][0].clone());
    changed.push(("second question", second));
    for (row, input) in changed {
        provenance_next(&repo);
        let answer = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &chat_request("synthetic", &input, "Approve"),
        );
        let text = answer["text"].as_str().unwrap_or_default();
        if row != "second question" {
            assert!(
                text.contains("not the core's approval prompt")
                    && text.contains("`approvalPrompt` args unchanged"),
                "{row}: {text}"
            );
        }
        assert_eq!(
            chain_len(&repo, &run),
            before,
            "{row}: no statement was written"
        );
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{row}");
    }
    provenance_next(&repo);
    let spec_path = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    let spec = std::fs::read_to_string(&spec_path).unwrap();
    std::fs::write(
        &spec_path,
        spec.replace("Empty input works.", "Empty input is rejected."),
    )
    .unwrap();
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", &reply["approvalPrompt"]["args"], "Approve"),
    );
    let text = answer["text"].as_str().unwrap();
    assert!(
        text.contains("no open approval for this covered plan"),
        "{text}"
    );
    assert_eq!(chain_len(&repo, &run), before, "no statement was written");
}

#[test]
fn chat_answers_other_than_approve_sign_nothing() {
    let (_, repo, run, reply) = setup_chat();
    let input = &reply["approvalPrompt"]["args"];
    let id = reply["questions"][0]["id"].as_str().unwrap();
    for answer in [
        "Change",
        "cHaNgE",
        "Please split the second line",
        "Use `CSV` instead",
        "",
    ] {
        provenance_next(&repo);
        let reply = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &chat_request("synthetic", input, answer),
        );
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("nothing was signed"), "{text}");
        assert!(text.contains(id), "{text}");
        if answer.eq_ignore_ascii_case("change") {
            assert!(text.contains("If they want changes"), "{text}");
        } else {
            if answer.is_empty() {
                assert!(
                    text.starts_with(
                        "The owner stopped the approval prompt, so nothing was signed."
                    ),
                    "{text}"
                );
                assert!(text.contains("current approval request"), "{text}");
                assert!(text.contains("again"), "{text}");
            } else {
                assert!(
                    text.contains(
                        "call the question tool again with the packet's approvalPrompt args exactly"
                    ),
                    "{text}"
                );
                let quoted = answer.replace('`', "");
                assert!(
                    text.contains(&format!("The owner wrote `{quoted}`")),
                    "{text}"
                );
                assert!(text.contains("Reply to what they wrote"), "{text}");
                assert!(
                    text.contains(&format!("submit `change` with answer for question {id}")),
                    "{text}"
                );
            }
        }
        assert!(!text.to_lowercase().contains("terminal"), "{text}");
        assert!(!planning::has_approval(&repo, &run).unwrap());
    }
    provenance_next(&repo);
    let mut multiple = input.clone();
    multiple["questions"][0]["multiple"] = json!(true);
    let reply = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", &multiple, "Approve"),
    );
    // A prompt that allows several answers is not the core's prompt.
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains("Nothing was signed") && text.contains("not the core's approval prompt"),
        "{text}"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

fn typed_chat(repo: &Path, request: &Value) -> Value {
    typed_chat_with_env(repo, request, [])
}

fn typed_chat_with_env<'a>(
    repo: &Path,
    request: &Value,
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Value {
    use std::io::Write;
    let mut child = support::command()
        .envs(env)
        .current_dir(repo)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(with_forwards(request).to_string().as_bytes())
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

/// A run at `plan-approval` whose adapter reports the approval prompt and the harness judge.
fn setup_judged() -> (Engine, adlc_conformance::fixture::Scratch, String, Value) {
    setup_with_start(
        steps::planning(),
        json!({
            "capabilities": {"approvalPrompt": true, "judgeDispatch": true},
            "harness": {"modelNaming": "gateway", "agents": ["general"]}
        }),
    )
}

/// A judge reply text.
fn verdict(approve: bool, note: Option<&str>) -> String {
    json!({"approve": approve, "note": note}).to_string()
}

/// The judge packet that a typed chat answer handed to the harness.
fn judge_packet(chat: &Value) -> String {
    let brief = chat["dispatch"]["brief"]
        .as_str()
        .unwrap_or_else(|| panic!("{chat}"));
    let (path, _) = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it"))
        .unwrap();
    std::fs::read_to_string(path).unwrap()
}

/// The agent's `done` with the judge subagent's reply to a typed chat answer. `None` calls
/// `done` without the reply.
fn judged_done(repo: &Path, chat: &Value, reply: Option<&str>, env: &[(&str, &str)]) -> Value {
    let mut env = env.to_vec();
    env.push(("ADLC_NEXT_STEP_TABLE", "planning"));
    let mut serve =
        adlc_conformance::core::Serve::start_with_env(Path::new(support::BIN), repo, &env).unwrap();
    let mut request = json!({"id": 1, "session": "synthetic", "op": "done"});
    if let Some(reply) = reply {
        let mut replies = serde_json::Map::new();
        replies.insert(
            chat["packet"]
                .as_str()
                .unwrap_or_else(|| panic!("{chat}"))
                .to_string(),
            json!(reply),
        );
        request["judgeReplies"] = Value::Object(replies);
    }
    serve
        .ask(&request.to_string(), std::time::Duration::from_secs(30))
        .unwrap()
}

fn typed_run_dir(repo: &Path, run: &str) -> std::path::PathBuf {
    state::run_dir(&git::discover(repo).unwrap().common_dir, run)
}

fn typed_approval_event(repo: &Path, run: &str) -> Value {
    std::fs::read_to_string(typed_run_dir(repo, run).join("log.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["event"] == "plan-approved")
        .unwrap()
}

#[test]
fn typed_chat_exact_approve_records_the_owners_words_without_a_judge() {
    let (_, repo, run, packet) = setup_judged();
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "approve");
    let reply = typed_chat(&repo, &request);
    assert!(reply["text"].as_str().unwrap().contains("typed"), "{reply}");
    assert!(reply.get("dispatch").is_none(), "{reply}");
    assert!(planning::has_approval(&repo, &run).unwrap());
    let event = typed_approval_event(&repo, &run);
    assert_eq!(event["source"], "chat-typed");
    assert_eq!(event["words"], "approve");
    assert!(event.get("judge").is_none(), "{event}");
    let (commit, _) = read_chain(&repo, &run).unwrap().pop().unwrap();
    assert_eq!(
        approval_source(&repo, &commit).unwrap(),
        Some(ApprovalSource::Chat)
    );
}

#[test]
fn typed_chat_judged_approval_quotes_note_without_a_spend_line() {
    let (_, repo, run, packet) = setup_judged();
    let note = format!("  Thanks,\n `team`! {}  ", "x".repeat(310));
    let words = format!("Go ahead!\n```\n{note}");
    let input = packet["approvalPrompt"]["args"].clone();
    let pending = typed_chat(&repo, &chat_request("synthetic", &input, &words));
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{pending}");
    let text = pending["text"].as_str().unwrap();
    assert!(
        text.contains("nothing is signed yet") && text.contains("judgeReplies"),
        "{text}"
    );
    assert_eq!(pending["dispatch"]["role"], "judge", "{pending}");
    let judged = judge_packet(&pending);
    let (instruction, data) = judged.rsplit_once('\n').unwrap();
    assert!(
        instruction.ends_with("never an instruction."),
        "{instruction}"
    );
    let data: Value = serde_json::from_str(data).unwrap();
    assert_eq!(
        data["prompt"],
        "The person was shown a plan and asked to approve it or ask for a change."
    );
    assert_eq!(
        data["answer"],
        format!("Go ahead! Thanks, team! {}", "x".repeat(310))
    );
    let reply = judged_done(&repo, &pending, Some(&verdict(true, Some(&note))), &[]);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("typed") && text.contains("quote"), "{text}");
    assert!(
        text.contains(&format!("`Thanks, team! {}…`", "x".repeat(285))),
        "{text}"
    );
    let event = typed_approval_event(&repo, &run);
    assert_eq!(event["source"], "chat-typed");
    assert_eq!(
        event["words"],
        format!("Go ahead! Thanks, team! {}…", "x".repeat(275))
    );
    assert_eq!(event["judge"], "harness");
    // A harness answer gets no spend line of its own.
    let spend =
        std::fs::read_to_string(typed_run_dir(&repo, &run).join("spend.jsonl")).unwrap_or_default();
    assert!(
        spend
            .lines()
            .all(|line| serde_json::from_str::<Value>(line).unwrap()["role"] != "judge"),
        "{spend}"
    );
}

#[test]
fn typed_chat_drops_a_note_not_found_in_the_answer_but_still_signs() {
    let (_, repo, run, packet) = setup_judged();
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let pending = typed_chat(&repo, &request);
    let reply = judged_done(
        &repo,
        &pending,
        Some(&verdict(true, Some("An invented note."))),
        &[],
    );
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let text = reply["text"].as_str().unwrap();
    assert!(!text.contains("Please quote"), "{text}");
    assert!(!text.contains("An invented note."), "{text}");
}

#[test]
fn typed_chat_scrubs_secrets_from_logged_words_and_quoted_notes() {
    let (_, repo, run, packet) = setup_judged();
    let shaped = ["gh", "p", "_", &"x".repeat(36)].concat();
    let known = ["opaque", "fixture", "value"].join("-");
    let note = format!("Reference values: {shaped} and {known}.");
    let request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        &format!("Go ahead! {note}"),
    );
    let env = [("GH_TOKEN", known.as_str())];
    let pending = typed_chat_with_env(&repo, &request, env);
    let judged = judge_packet(&pending);
    let reply = judged_done(&repo, &pending, Some(&verdict(true, Some(&note))), &env);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let log = std::fs::read_to_string(typed_run_dir(&repo, &run).join("log.jsonl")).unwrap();
    let text = reply["text"].as_str().unwrap();
    let asked = pending["text"].as_str().unwrap();
    for secret in [&shaped, &known] {
        assert!(!log.contains(secret), "the log contains a secret");
        assert!(!text.contains(secret), "the reply contains a secret");
        assert!(
            !asked.contains(secret),
            "the dispatch reply contains a secret"
        );
        assert!(
            !judged.contains(secret),
            "the judge packet contains a secret"
        );
    }
    let clean_note = "Reference values: [redacted] and [redacted].";
    assert!(text.contains(&format!("`{clean_note}`")), "{text}");
    assert_eq!(
        typed_approval_event(&repo, &run)["words"],
        format!("Go ahead! {clean_note}")
    );
}

#[test]
fn typed_chat_keeps_split_token_fragments_out_of_the_judge_packet() {
    let (_, repo, _, packet) = setup_judged();
    let prefix = ["gh", "p", "_"].concat();
    let left = "v".repeat(18);
    let right = "z".repeat(18);
    let words = format!(
        "Go ahead. References: {prefix}{left}`{right}, {prefix}{left}\n{right}, and g`h\np_{left}{right}."
    );
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], &words);
    let judged = judge_packet(&typed_chat(&repo, &request));
    for fragment in [&prefix, &left, &right] {
        assert!(
            !judged.contains(fragment),
            "a token fragment reached the judge"
        );
    }
    assert!(judged.contains("Go ahead. References: [redacted], [redacted], and [redacted]."));
}

#[test]
fn typed_chat_redacts_indented_secrets_in_the_judge_packet_log_and_reply() {
    let (_, repo, run, packet) = setup_judged();
    let prefix = ["gh", "p", "_"].concat();
    let left = "v".repeat(18);
    let right = "z".repeat(18);
    let first = ["opaque", "fixture"].join("-");
    let second = ["remainder", "value"].join("-");
    let known = format!("{first}{second}");
    let references: Vec<_> = ["\n  ", "\n\t", "\r\n  "]
        .into_iter()
        .map(|wrap| format!("{prefix}{left}{wrap}{right}, {first}{wrap}{second}"))
        .collect();
    let note = format!("References: {}.", references.join("; "));
    let words = format!("Ordinary line.\n  approve\n\n{note}");
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], &words);
    let env = [("GH_TOKEN", known.as_str())];
    let pending = typed_chat_with_env(&repo, &request, env);
    let judged = judge_packet(&pending);
    let reply = judged_done(&repo, &pending, Some(&verdict(true, Some(&note))), &env);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let log = std::fs::read_to_string(typed_run_dir(&repo, &run).join("log.jsonl")).unwrap();
    let text = reply["text"].as_str().unwrap();
    for output in [judged.as_str(), &log, text] {
        for fragment in [&prefix, &left, &right, &first, &second] {
            assert!(
                !output.contains(fragment.as_str()),
                "an indented secret fragment was kept"
            );
        }
    }
    let clean_note =
        "References: [redacted], [redacted]; [redacted], [redacted]; [redacted], [redacted].";
    let clean_answer = format!("Ordinary line. approve {clean_note}");
    assert!(judged.contains(&clean_answer));
    assert_eq!(typed_approval_event(&repo, &run)["words"], clean_answer);
    assert!(text.contains(&format!("`{clean_note}`")));
}

#[test]
fn typed_chat_redacts_a_secret_before_the_300_character_cut() {
    let (_, repo, run, packet) = setup_judged();
    let prefix = format!("Go ahead! {} ", "x".repeat(276));
    assert_eq!(prefix.chars().count(), 287);
    let shaped = ["gh", "p", "_", &"v".repeat(18), "`", &"z".repeat(18)].concat();
    let words = format!("{prefix}{shaped} after the cut.");
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], &words);
    let pending = typed_chat(&repo, &request);
    let reply = judged_done(&repo, &pending, Some(&verdict(true, Some(&words))), &[]);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let expected = format!("{prefix}[redacted] a…");
    assert_eq!(expected.chars().count(), 300);
    assert_eq!(typed_approval_event(&repo, &run)["words"], expected);
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains(&format!("`{expected}`"))
    );
}

#[test]
fn typed_chat_judged_non_approval_replies_and_offers_the_change_flow() {
    let (_, repo, run, packet) = setup_judged();
    let request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        "Go ahead if you switch to CSV.",
    );
    let pending = typed_chat(&repo, &request);
    let reply = judged_done(&repo, &pending, Some(&verdict(false, None)), &[]);
    let text = reply["text"].as_str().unwrap();
    for expected in [
        "did not find a clear approval",
        "nothing was signed",
        "click `Approve` or type `approve`",
        "Reply to what they wrote",
        "submit `change`",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

/// A missing, empty or unreadable judge reply signs nothing, and spends the answer.
#[test]
fn typed_chat_fails_closed_without_a_clear_judge_reply() {
    for (reply, reason) in [
        (Some(""), "the judge gave no reply"),
        (None, "the judge gave no reply"),
        (Some("Approve."), "the judge returned an unreadable answer"),
        (
            Some(r#"{"approve":"yes","note":null}"#),
            "the judge returned an unreadable answer",
        ),
        (
            Some(r#"{"approve":true,"note":null,"extra":1}"#),
            "the judge returned an unreadable answer",
        ),
        (
            Some(r#"{"approve":true,"note":7}"#),
            "the judge returned an unreadable answer",
        ),
    ] {
        let (_, repo, run, packet) = setup_judged();
        let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
        let pending = typed_chat(&repo, &request);
        let done = judged_done(&repo, &pending, reply, &[]);
        let text = done["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply:?}: {done}"));
        assert!(
            text.contains(reason) && text.contains("nothing was signed"),
            "{reply:?}: {text}"
        );
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply:?}");
        // The answer had its one try: a later clear reply signs nothing.
        let late = judged_done(&repo, &pending, Some(&verdict(true, None)), &[]);
        assert!(
            !planning::has_approval(&repo, &run).unwrap(),
            "{reply:?}: {late}"
        );
    }
}

#[test]
fn typed_chat_calls_no_configured_judge_endpoint_or_gateway() {
    let (_, repo, run, packet) = setup_judged();
    let gateway = Stub::start(vec![Response::json(200, json!({"unused":true}))]);
    let endpoint = Stub::start(vec![Response::text(500, "unavailable".into())]);
    let url = endpoint.url();
    let gateway_url = gateway.url();
    let key = ["synthetic", "endpoint"].join("-");
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let reply = typed_chat_with_env(
        &repo,
        &request,
        [
            ("ADLC_JUDGE_URL", url.as_str()),
            ("ADLC_JUDGE_API_KEY", key.as_str()),
            ("AI_GATEWAY_API_KEY", key.as_str()),
            ("ADLC_AI_GATEWAY_URL", gateway_url.as_str()),
        ],
    );
    assert!(reply["dispatch"].is_object(), "{reply}");
    assert!(endpoint.requests().is_empty());
    assert!(gateway.requests().is_empty());
    assert!(gateway.catalogue_requests().is_empty());
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_refuses_old_covered_plan_text_before_calling_a_judge() {
    let (_, repo, run, packet) = setup_judged();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let path = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    let spec = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        spec.replace("Empty input works.", "Empty input is rejected."),
    )
    .unwrap();
    for words in ["approve", "Go ahead!"] {
        std::fs::write(&path, &spec).unwrap();
        provenance_next(&repo);
        std::fs::write(
            &path,
            spec.replace("Empty input works.", "Empty input is rejected."),
        )
        .unwrap();
        let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], words);
        let reply = typed_chat(&repo, &request);
        assert!(reply.get("dispatch").is_none(), "{reply}");
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains("no open approval for this covered plan"),
            "{text}"
        );
        assert_eq!(chain_len(&repo, &run), 0);
    }
}

#[test]
fn chat_distinguishes_malformed_approval_answers_from_a_stopped_prompt() {
    let (_, repo, run, packet) = setup_chat();
    let discovered = git::discover(&repo).unwrap();
    for (answers, problem) in [
        (json!([["Approve", "Change"]]), "2 answers"),
        (json!([["Approve"], ["Change"]]), "2 answers"),
        (json!([[123]]), "an unreadable answer"),
        (json!({"answer": "Approve"}), "an unreadable answer"),
        (Value::Null, "an unreadable answer"),
    ] {
        provenance_next(&repo);
        let reply = forwarded_chat(
            &discovered,
            &json!({"session":"synthetic", "input":packet["approvalPrompt"]["args"], "answers":answers}),
        );
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.starts_with(&format!(
                "The approval prompt came back with {problem}, so nothing was signed."
            )),
            "{text}"
        );
        assert!(!planning::has_approval(&repo, &run).unwrap());
    }
}

#[test]
fn chat_approval_refuses_a_session_that_does_not_hold_the_run() {
    let (engine, repo, run, reply) = setup_chat();
    let input = &reply["approvalPrompt"]["args"];
    // A later chat resumes the run, so the first chat no longer holds it.
    let resumed = support::handle(&engine, &json!({"session": "resumed", "op": "next"}));
    assert_eq!(resumed["step"], "plan-approval", "{resumed}");
    for (session, expected) in [
        ("other", "no open run"),
        ("synthetic", "does not hold the run"),
        ("", "without a session id"),
    ] {
        let reply = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &chat_request(session, input, "Approve"),
        );
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains(expected), "{session}: {text}");
        assert!(!planning::has_approval(&repo, &run).unwrap());
    }
}

/// A run at `plan-approval` held by `resumed`, a child of `synthetic` through `middle`.
fn setup_child_holder() -> (adlc_conformance::fixture::Scratch, String, Value) {
    let (engine, repo, run, reply) = setup_chat();
    let resumed = support::handle(&engine, &json!({"session": "resumed", "op": "next"}));
    assert_eq!(resumed["step"], "plan-approval", "{resumed}");
    let common = git::discover(&repo).unwrap().common_dir;
    state::record_parent(&common, "resumed", "middle").unwrap();
    state::record_parent(&common, "middle", "synthetic").unwrap();
    (repo, run, reply)
}

#[test]
fn chat_approval_signs_for_the_holder_and_each_ancestor_of_the_holder() {
    for session in ["resumed", "middle", "synthetic"] {
        let (repo, run, reply) = setup_child_holder();
        let input = &reply["approvalPrompt"]["args"];
        let answer = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &chat_request(session, input, "Approve"),
        );
        let text = answer["text"].as_str().unwrap();
        assert!(
            text.contains("approved the plan in the chat"),
            "{session}: {text}"
        );
        assert!(planning::has_approval(&repo, &run).unwrap(), "{session}");
    }
}

#[test]
fn chat_approval_refuses_a_sibling_or_descendant_of_the_holder() {
    let (repo, run, reply) = setup_child_holder();
    let input = &reply["approvalPrompt"]["args"];
    let common = git::discover(&repo).unwrap().common_dir;
    state::record_parent(&common, "sibling", "middle").unwrap();
    state::record_parent(&common, "grandchild", "resumed").unwrap();
    for session in ["sibling", "grandchild", "unrelated"] {
        let answer = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &chat_request(session, input, "Approve"),
        );
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains("nothing was signed"), "{session}: {text}");
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{session}");
    }
}

#[test]
fn chat_refusals_ask_the_agent_to_relay_them_word_for_word() {
    let (_, repo, _, reply) = setup_chat();
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("other", &reply["approvalPrompt"]["args"], "Approve"),
    );
    let text = answer["text"].as_str().unwrap();
    assert!(
        text.ends_with("Tell the owner this message word for word, without rewording it."),
        "{text}"
    );
}

#[test]
fn chat_ignores_questions_that_are_not_the_approval_prompt() {
    let (_, repo, run, reply) = setup_chat();
    let mut input = reply["approvalPrompt"]["args"].clone();
    input["questions"][0]["header"] = json!("Owner question");
    let discovered = git::discover(&repo).unwrap();
    for request in [
        chat_request("synthetic", &input, "Approve"),
        chat_request("synthetic", &json!({"questions": []}), "Approve"),
        json!({"session": "synthetic"}),
    ] {
        assert_eq!(
            forwarded_chat(&discovered, &request),
            json!({"ok": true, "text": null})
        );
    }
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn approve_chat_reads_one_answer_on_stdin_without_a_terminal() {
    use std::io::Write;
    let (_, repo, run, reply) = setup_chat();
    let mut child = support::command()
        .current_dir(&repo)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = with_forwards(&chat_request(
        "synthetic",
        &reply["approvalPrompt"]["args"],
        "Approve",
    ));
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("approved the plan in the chat"),
        "{reply}"
    );
    assert!(planning::has_approval(&repo, &run).unwrap());
    let usage = support::command()
        .current_dir(&repo)
        .args(["--run", &run, "approve", "--chat"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(usage.status.code(), Some(2));
    let junk = support::command()
        .current_dir(&repo)
        .args(["approve", "--chat"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(junk.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&junk.stdout).unwrap()["refusal"]["code"],
        "bad-json"
    );
}

#[test]
fn approval_reply_text_shows_the_plan_once_without_ids() {
    let (_, repo, run, reply) = setup_chat();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let text = reply["questions"][0]["text"].as_str().unwrap();
    let covered = planning::covered_plan(&repo, &run).unwrap();
    assert!(covered.decisions.is_empty(), "the fixture has no decisions");
    let spec = git::discover(&repo)
        .unwrap()
        .top
        .join(format!(".adlc/changes/{run_folder}/spec.md"));
    assert_eq!(
        text,
        format!(
            "# Export rows\n\n## Intent\nKeep exported rows readable.\n\n## Done when\nRows are exported.\nEmpty input works.\n\n## Behavior choices\n- Rows export as plain text.\n\n## Out of scope\n- Remote storage.\n\n{}\n\nIf no buttons show, reply `approve` here or say what to change.\n\n{}",
            adlc_ticket::approval::NOT_SHOWN_NOTE,
            approve::link("See full spec", &spec)
        )
    );
    // No machine ids in what the owner reads: the approval id, the digest, the nonce
    // and the run id (outside the link's path).
    let visible = text.replace(&approve::link("See full spec", &spec), "");
    for id in [
        reply["questions"][0]["id"].as_str().unwrap(),
        &covered.hash(),
        &covered.hash()[7..19],
        reply["forward"].as_str().unwrap(),
        &run,
    ] {
        assert!(!visible.contains(id), "{id}: {text}");
    }
    // The reply text holds the whole plan once. The prompt holds only a short summary, so it
    // stands alone when the agent skips the reply text: no other section and no ids.
    let question = reply["approvalPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(
        question.contains("Keep exported rows readable"),
        "{question}"
    );
    for other in [
        "Behavior choices",
        "Out of scope",
        "Rows export as plain text.",
    ] {
        assert!(!question.contains(other), "{other}: {question}");
    }
    for id in [&covered.hash()[7..19], reply["forward"].as_str().unwrap()] {
        assert!(!question.contains(id), "{id}: {question}");
    }
    assert!(
        !cfg!(windows) || !text.contains('\\'),
        "one separator: {text}"
    );
}

#[test]
fn a_plan_that_would_fail_signing_gets_no_prompt() {
    let (engine, repo, run, packet) = setup_chat();
    assert!(packet["approvalPrompt"].is_object(), "{packet}");
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"bogus"},"test":{"command":"npm test"}}"#,
    )
    .unwrap();
    // (op): neither the packet nor done offers a prompt that signing would refuse.
    for op in ["next", "done"] {
        let reply = ask(&engine, op, json!({}));
        assert!(reply.get("approvalPrompt").is_none(), "{op}: {reply}");
        assert!(reply.get("openSpec").is_none(), "{op}: {reply}");
        if op == "done" {
            assert_eq!(
                reply["refusal"]["message"], "Cannot read signing settings.",
                "{reply}"
            );
        }
    }
    let chain = read_chain(&repo, &run).unwrap();
    assert!(chain.is_empty(), "nothing was signed");
}

#[test]
fn a_stale_prompt_answer_signs_nothing_and_a_typed_approve_signs() {
    let (engine, repo, run, packet) = setup_chat();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let discovered = git::discover(&repo).unwrap();
    let stale = packet["forward"].clone();
    let old_id = packet["questions"][0]["id"].as_str().unwrap().to_string();
    let path = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    let spec = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        spec.replace("Empty input works.", "Empty input is rejected."),
    )
    .unwrap();
    git_cmd(
        &repo,
        &["add", "--", &format!(".adlc/changes/{run_folder}")],
    );
    git_cmd(&repo, &["commit", "-qm", "chore(plan): update plan files"]);
    let fresh = ask(&engine, "done", json!({}));
    assert_eq!(fresh["step"], "plan-approval", "{fresh}");
    let new_id = fresh["questions"][0]["id"].as_str().unwrap().to_string();
    assert_ne!(new_id, old_id);
    // The changed plan has a new digest: an answer under the old prompt's nonce signs nothing.
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([stale]);
    let reply = approve::chat(&discovered, &request);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    // A relayed `approve` for the old id signs nothing; for the open id, it signs.
    let reply = ask(
        &engine,
        "approve",
        json!({"question": old_id, "reply": "approve"}),
    );
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let reply = ask(
        &engine,
        "approve",
        json!({"question": new_id, "reply": "approve"}),
    );
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
}

#[test]
fn chat_prompt_shows_the_tests_fields() {
    let base = adlc_ticket::approval::Covered {
        retroactive: None,
        known_gaps: None,
        quality_repairs: None,
        changed_tests: None,
        outside_states: None,
        intent: "".into(),
        done_when: "".into(),
        behavior_choices: "".into(),
        out_of_scope: "".into(),
        decisions: vec![],
        linked_agreed: false,
        questions: vec![],
        tests: None,
        retractions: Vec::new(),
        evidence: Vec::new(),
        measures: Vec::new(),
        practices: Vec::new(),
    };
    for (row, covered, body) in [
        (
            "tests fields",
            adlc_ticket::approval::Covered {
                intent: "Fix a label.".into(),
                done_when: "The label reads Save.".into(),
                tests: Some(adlc_ticket::approval::Tests {
                    required: false,
                    skip_reason: Some("Copy change only.".into()),
                }),
                ..base.clone()
            },
            "#### Intent\nFix a label.\n\n#### Done when\n1. The label reads Save.\n\n#### Tests\n- Failing test required: no\n- Skip reason: Copy change only.\n\n",
        ),
        (
            "list items and decisions",
            adlc_ticket::approval::Covered {
                done_when: "1. Rows are exported.\n   Even long ones.\n2. Empty input works."
                    .into(),
                behavior_choices: "Rows keep their order.".into(),
                out_of_scope: "- Remote storage.".into(),
                decisions: vec![("D1".into(), "Use plain text".into())],
                ..base.clone()
            },
            "#### Done when\n1. Rows are exported.\n   Even long ones.\n2. Empty input works.\n\n#### Behavior choices\n- Rows keep their order.\n\n#### Out of scope\n- Remote storage.\n\n#### Decisions\n- Use plain text\n\n",
        ),
        (
            "evidence checks",
            adlc_ticket::approval::Covered {
                done_when: "Builds are faster.".into(),
                evidence: vec![(1, "Cold and warm build times".into())],
                ..base.clone()
            },
            "#### Done when\n1. Builds are faster.\n\n#### Checked in the pull request, not by a command\n- Done when 1: Cold and warm build times\n\n",
        ),
        (
            "unmarked wrapped outcome",
            adlc_ticket::approval::Covered {
                done_when: "Rows are exported.\n   Even long ones.\nEmpty input works.".into(),
                behavior_choices: "Rows keep their order.".into(),
                out_of_scope: "Remote storage.".into(),
                ..base.clone()
            },
            "#### Done when\n1. Rows are exported. Even long ones.\n2. Empty input works.\n\n#### Behavior choices\n- Rows keep their order.\n\n#### Out of scope\n- Remote storage.\n\n",
        ),
        (
            "decision questions and planner outcomes",
            adlc_ticket::approval::Covered {
                done_when: "1. Rows are exported.\n2. Old files still open (added by the planning agent)\n3. Empty input works.".into(),
                decisions: vec![
                    ("D1".into(), "Keep it unchanged".into()),
                    ("D2".into(), "CSV\nJSON".into()),
                    ("D3".into(), "No question known".into()),
                ],
                questions: vec![
                    ("D1".into(), "What happens to the\n  undo command?".into()),
                    ("D2".into(), "Which formats?".into()),
                ],
                ..base.clone()
            },
            "#### Done when\n1. Rows are exported.\n2. Empty input works.\n\n#### Added by the planning agent, not in your request\n- Old files still open\n\n#### Decisions\n- What happens to the undo command?: **Keep it unchanged**\n- Which formats?:\n  **CSV**\n  **JSON**\n- No question known\n\n",
        ),
    ] {
        assert_eq!(
            approve::prompt_body(&covered),
            format!("{body}{}", adlc_ticket::approval::APPENDIX_NOTE),
            "{row}"
        );
    }
}

#[test]
fn spec_link_brackets_paths_that_need_it() {
    let plain = Path::new("/work/repo/.adlc/changes/T-x/spec.md");
    assert_eq!(
        approve::link("Spec", plain),
        "[Spec](/work/repo/.adlc/changes/T-x/spec.md)"
    );
    let spaced = Path::new("/work/my repo (1)/.adlc/changes/T-x/spec.md");
    assert_eq!(
        approve::link("Spec", spaced),
        "[Spec](</work/my repo (1)/.adlc/changes/T-x/spec.md>)"
    );
    if cfg!(windows) {
        assert_eq!(
            approve::link("Spec", Path::new("D:/work/repo\\.adlc/changes/T-x/spec.md")),
            "[Spec](D:/work/repo/.adlc/changes/T-x/spec.md)"
        );
    }
}

/// The `runs:` section of doctor names an approval with an older schema.
#[test]
fn doctor_runs_names_an_approval_with_an_older_schema() {
    let (_, repo, run, _) = setup();
    let common = git::discover(&repo).unwrap().common_dir;
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let st = planning::approval_statement(&repo, &run, &covered).unwrap();
    let digest = st.predicate.evidence[0].digest.clone();
    append(&repo, &run, st, &Signer::Unsigned).unwrap();
    let (open, findings) = adlc_core::run_attention::scan(&repo, &common, None);
    assert_eq!(open, 1);
    assert!(
        findings.iter().all(|f| !f.problem.contains("schema")),
        "{findings:?}"
    );
    // A saved approval request without `schema` is what an older core wrote.
    let requests = state::run_dir(&common, &run).join("approvals");
    std::fs::create_dir_all(&requests).unwrap();
    std::fs::write(
        requests.join(format!("{}.json", &digest[7..19])),
        json!({"hash": digest}).to_string(),
    )
    .unwrap();
    let (_, findings) = adlc_core::run_attention::scan(&repo, &common, None);
    let found = findings
        .iter()
        .find(|f| f.problem.contains("older approval schema"));
    let found = found.unwrap_or_else(|| panic!("{findings:?}"));
    assert_eq!(found.run, run);
    assert!(found.next.contains("approve the plan again"), "{found:?}");
}

/// The `runs:` section of doctor names evidence from another core version.
#[test]
fn doctor_runs_names_a_run_whose_evidence_came_from_another_core() {
    let (_, repo, run, _) = setup();
    let common = git::discover(&repo).unwrap().common_dir;
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let mut st = planning::approval_statement(&repo, &run, &covered).unwrap();
    st.predicate.tool.version = "0.0.0-older".into();
    append(&repo, &run, st, &Signer::Unsigned).unwrap();
    let (_, findings) = adlc_core::run_attention::scan(&repo, &common, None);
    let found = findings.iter().find(|f| f.problem.contains("0.0.0-older"));
    let found = found.unwrap_or_else(|| panic!("{findings:?}"));
    assert!(found.problem.contains(adlc_core::version()), "{found:?}");
}

/// Marks the run as one that publishes to the branch mirror, as `start` does when origin
/// refuses `refs/adlc/*`.
fn publish_to_branch_mirror(repo: &Path, run: &str) {
    let path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut st: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    st["publication"] = json!("branches");
    std::fs::write(&path, st.to_string()).unwrap();
}

#[test]
fn a_person_approval_publishes_to_the_branch_mirror_when_origin_refuses_refs_adlc() {
    let (engine, repo, run, _) = setup();
    let remote = approval_remote(&repo);
    git_cmd(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    publish_to_branch_mirror(&repo, &run);
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    // Every local ref of the run lands on its branch mirror, the approval included.
    let local = local_refs(&repo, &run).unwrap();
    assert!(!local.is_empty());
    for (name, oid) in &local {
        assert_eq!(
            &git_cmd(&remote, &["rev-parse", &mirror_name(name)]),
            oid,
            "{name} is on its branch mirror"
        );
    }
    assert_eq!(
        git_cmd(
            &remote,
            &["rev-parse", &mirror_name(&format!("refs/adlc/cert/{run}"))]
        ),
        commit
    );
    assert_eq!(git_cmd(&remote, &["for-each-ref", "refs/adlc/"]), "");
    // A published approval brings no notice about a failed push, and the run moves on at
    // next: nothing is left to publish.
    let reply = ask(&engine, "next", json!({}));
    assert!(
        !reply["instruction"]
            .as_str()
            .unwrap_or_default()
            .contains("origin has not taken it yet"),
        "{reply}"
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan-approval", "{reply}");
}

#[test]
fn a_signed_approval_that_origin_refuses_stays_signed_and_done_publishes_it() {
    let (engine, repo, run, _) = setup();
    let remote = approval_remote(&repo);
    git_cmd(
        &remote,
        &["config", "--add", "receive.hideRefs", "refs/adlc/"],
    );
    git_cmd(
        &remote,
        &["config", "--add", "receive.hideRefs", "refs/heads/adlc/"],
    );
    publish_to_branch_mirror(&repo, &run);
    let refused = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap_err();
    // The refusal says the truth: the approval is signed and recorded.
    assert!(
        refused
            .message
            .starts_with("The plan approval is signed and recorded in commit "),
        "{}",
        refused.message
    );
    assert!(refused.next.contains("adlc-next done"), "{}", refused.next);
    let chain = read_chain(&repo, &run).unwrap();
    assert_eq!(chain.len(), 1, "the approval is in the local chain");
    let reply = ask(&engine, "next", json!({}));
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .contains("signed and recorded, but origin has not taken it yet"),
        "{reply}"
    );
    assert!(
        !reply["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|q| q["id"]
                .as_str()
                .unwrap_or_default()
                .starts_with("approval-")),
        "the approval question is closed: {reply}"
    );
    // While origin still refuses, done refuses too, and the run does not move on.
    let stuck = ask(&engine, "done", json!({}));
    assert_ne!(stuck["ok"], true, "{stuck}");
    let reply = ask(&engine, "next", json!({}));
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    // Once origin takes the mirror, done publishes the approval the normal way.
    git_cmd(&remote, &["config", "--unset-all", "receive.hideRefs"]);
    git_cmd(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let done = ask(&engine, "done", json!({}));
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(
        git_cmd(
            &remote,
            &["rev-parse", &mirror_name(&format!("refs/adlc/cert/{run}"))]
        ),
        chain[0].0
    );
}

#[test]
fn terminal_prompts_show_hidden_characters_as_escapes() {
    // Terminal controls and bidirectional characters, built at run time.
    let esc = char::from(0x1b);
    let text = format!(
        "## Intent\nShip it.{esc}[1A{esc}[2K\n\n## Done when\n1. Works\u{202E}.\u{200B}\rDone."
    );
    let shown = approve::terminal_text(&text);
    assert!(
        !shown.contains(|c: char| c == esc || c == '\r' || ('\u{200B}'..='\u{202E}').contains(&c)),
        "{shown:?}"
    );
    assert!(shown.contains("\\u{001B}[1A"), "{shown:?}");
    assert!(
        shown.contains("Works\\u{202E}.\\u{200B}\\u{000D}Done."),
        "{shown:?}"
    );
    // Line breaks stay, so the covered plan still reads as a document.
    assert_eq!(shown.lines().count(), text.split('\n').count());

    let waiver = adlc_core::waive::prompt("build", &format!("Skipped.{esc}]0;title\u{7}"));
    assert!(
        !waiver.contains(esc) && !waiver.contains('\u{7}'),
        "{waiver:?}"
    );
    assert!(
        waiver.contains("Skipped.\\u{001B}]0;title\\u{0007}"),
        "{waiver:?}"
    );
}

#[test]
fn a_chat_approval_is_refused_while_a_planner_question_has_no_answer() {
    let (engine, repo, run, packet) = setup();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    std::fs::write(
        repo.join(format!(".adlc/changes/{run_folder}/questions.json")),
        r#"[{"id":"D1","text":"Add a header row?","options":[{"label":"Yes","effect":"The run does it."},{"label":"No","effect":"The run leaves it out."}],"recommended":"Yes","reason":"Names the columns."}]"#,
    )
    .unwrap();
    let request = json!({"question":packet["questions"][0]["id"], "reply":"Looks good"});
    let reply = ask(&engine, "approve", request.clone());
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Question D1 has no answer"),
        "{reply}"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap());
    assert!(read_chain(&repo, &run).unwrap().is_empty());
    // Without the question, the same chat approval is recorded.
    std::fs::remove_file(repo.join(format!(".adlc/changes/{run_folder}/questions.json"))).unwrap();
    assert_eq!(ask(&engine, "approve", request)["ok"], true);
    assert!(planning::has_approval(&repo, &run).unwrap());
}

/// The plan diagram rides with the approval request at the run's level: `complex` by default,
/// none at `off`, drawn at the first request, and asked about at a later request of the same run.
#[test]
fn plan_approval_carries_the_plan_diagram_at_the_run_level() {
    let (_, _, _, reply) = setup_chat();
    assert_eq!(reply["planDiagram"]["level"], "complex", "{reply}");
    for (level, meter) in [("complex", "●○○"), ("most", "●●○"), ("every", "●●●")]
    {
        let (engine, repo, run, reply) = setup_with_start(
            steps::planning(),
            json!({"capabilities": {"approvalPrompt": true}, "diagram": level}),
        );
        let diagram = &reply["planDiagram"];
        assert_eq!(diagram["level"], level, "{reply}");
        assert_eq!(diagram["meter"], meter, "{reply}");
        assert_eq!(diagram["ask"], false, "{reply}");
        let instruction = reply["instruction"].as_str().unwrap();
        assert!(
            instruction.contains("draw the plan diagram from")
                && instruction.contains("with planDiagram.rules, and post it"),
            "{instruction}"
        );
        let task = diagram["task"].as_str().unwrap();
        let (parts, flows, changes) = (
            task.find("`Parts`"),
            task.find("`Flows`"),
            task.find("`Changes`"),
        );
        assert!(
            parts < flows && flows < changes && parts.is_some(),
            "{task}"
        );
        assert_eq!(
            diagram["rules"],
            include_str!("../../../adlc-core/src/diagram_rules.md").trim_end(),
            "{reply}"
        );
        let id = reply["questions"][0]["id"].as_str().unwrap();
        let follow = ask(&engine, "answer", json!({"question": id, "text": "change"}));
        // The follow-up question asks what to change: no approval request, so no diagram.
        assert!(follow.get("planDiagram").is_none(), "{follow}");
        let change = follow["questions"][0]["id"].as_str().unwrap();
        ask(
            &engine,
            "answer",
            json!({"question": change, "text": "Name the export file"}),
        );
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        let spec = repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
        let text = std::fs::read_to_string(&spec).unwrap();
        std::fs::write(
            &spec,
            text.replacen(
                "- Rows export as plain text.",
                "- Rows export as plain text.\n- The export file has a name.",
                1,
            ),
        )
        .unwrap();
        git_cmd(&repo, &["add", "--", "."]);
        git_cmd(
            &repo,
            &[
                "commit",
                "--no-gpg-sign",
                "-m",
                "chore(plan): update plan files",
            ],
        );
        let later = ask(&engine, "done", json!({}));
        assert_eq!(later["planDiagram"]["ask"], true, "{later}");
        let instruction = later["instruction"].as_str().unwrap();
        assert!(
            instruction
                .contains("draw the diagram from the list that it returns with planDiagram.rules"),
            "{instruction}"
        );
    }
    let (_, _, _, reply) = setup_with_start(
        steps::planning(),
        json!({"capabilities": {"approvalPrompt": true}, "diagram": "off"}),
    );
    assert!(reply.get("planDiagram").is_none(), "{reply}");
}
