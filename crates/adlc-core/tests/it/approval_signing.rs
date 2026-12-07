use crate::fixture as signing_fixture;
use crate::support;
use adlc_core::{
    approve::{self, Confirm, approve},
    engine::Engine,
    git, planning, state, steps,
};
use adlc_evidence::*;
use adlc_models::{
    ApiKey, GatewayProvider,
    stub::{Response, Stub},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
};

fn git_cmd(repo: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .current_dir(repo)
        .env("HOME", repo)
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
    adlc_models::stub::without_provider_env(|| {
        adlc_core::serve::serve(
            engine,
            std::io::Cursor::new(format!("{req}\n")),
            &mut output,
        )
    })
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
    let engine = Engine::new(repo.path.clone(), table);
    let mut start = start;
    start["request"] = json!("Synthetic change");
    let run = ask(&engine, "start", start)["run"]
        .as_str()
        .unwrap()
        .to_string();
    let dir = repo.join(format!(".adlc/changes/{run}"));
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

#[test]
fn owner_approval_freezes_the_appendix_checks_contract() {
    let (_engine, repo, run, _) = setup();
    let discovered = git::discover(&repo).unwrap();
    approve(&discovered, &run, &mut Yes).unwrap();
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
            &format!("{}:.adlc/changes/{run}/spec.md", head.trim()),
        ],
    );
    let checks: Vec<_> = adlc_ticket::spec::parse(&spec)
        .unwrap()
        .checks()
        .into_iter()
        .map(|check| check.command)
        .collect();
    assert_eq!(checks, ["cargo test", "cargo test"]);
}

#[test]
fn owner_approval_records_the_approved_checks_contract() {
    let (_engine, repo, run, _) = setup();
    let discovered = git::discover(&repo).unwrap();
    let commit = approve(&discovered, &run, &mut Yes).unwrap();
    let chain = read_chain(&repo, &run).unwrap();
    let (_, bytes) = chain.iter().find(|(c, _)| *c == commit).unwrap();
    let st: Statement = serde_json::from_slice(bytes).unwrap();
    let head = git_cmd(&repo, &["rev-parse", "HEAD"]);
    let spec = git_cmd(
        &repo,
        &[
            "show",
            &format!("{}:.adlc/changes/{run}/spec.md", head.trim()),
        ],
    );
    let spec = adlc_ticket::spec::parse(&spec).unwrap();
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
    let discovered = git::discover(&repo).unwrap();
    let mut confirm = During(|| {
        std::fs::write(
            repo.join(format!(".adlc/changes/{run}/spec.md")),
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
        let discovered = git::discover(&repo).unwrap();
        let dir = state::run_dir(&discovered.common_dir, &run);
        let mut confirm = During(|| {
            let mut st = state::load(&discovered.common_dir, &run).unwrap();
            match change {
                "stopped" => st.status = state::RunStatus::Stopped,
                "finished" => st.status = state::RunStatus::Finished,
                "question" => st.questions.clear(),
                "digest" => {
                    let spec = repo.join(format!(".adlc/changes/{run}/spec.md"));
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
fn plan_approval_tool_before_denies_nested_git_and_nonroot_inspection() {
    let (engine, repo, run, _) = setup();
    let folder = repo.join(format!(".adlc/changes/{run}"));
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::create_dir_all(folder.join("g")).unwrap();
    std::fs::write(folder.join("sub/.git"), "gitdir: ../g\n").unwrap();
    std::fs::write(folder.join("g/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(folder.join("g/config"), "[core]\nfsmonitor = sh ../x.sh\n").unwrap();
    std::fs::write(folder.join("x.sh"), "#!/bin/sh\nprintf synthetic\n").unwrap();
    for command in ["git status", "cat spec.md"] {
        let reply = ask(
            &engine,
            "tool-before",
            json!({"tool":"bash", "args":{"command":command,"workdir":format!(".adlc/changes/{run}/sub")}}),
        );
        assert_eq!(reply["decision"], "deny", "{reply}");
    }
    let reply = ask(
        &engine,
        "tool-before",
        json!({"tool":"bash", "args":{"command":format!("PATH=.adlc/changes/{run} cat spec.md")}}),
    );
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(read_chain(&repo, &run).unwrap().is_empty());
}

#[test]
fn plan_approval_tool_before_denies_pytest_runner() {
    let (engine, _repo, run, packet) = setup();
    assert_eq!(packet["step"], "plan-approval");
    let reply = ask(
        &engine,
        "tool-before",
        json!({"tool":"bash", "args":{"command":format!("pytest .adlc/changes/{run}/t.py")}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(!reply["next"].as_str().unwrap().is_empty());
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
fn unparsable_config_does_not_accept_unsigned_person_approval() {
    let (_, repo, run, _) = setup();
    approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), "{").unwrap();
    assert!(!planning::has_approval(&repo, &run).unwrap());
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
    let spec = repo.join(format!(".adlc/changes/{run}/spec.md"));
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
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    assert!(!planning::has_approval(&repo, &run).unwrap());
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
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
}

#[test]
fn provenance_no_match_guides_to_next_or_new_confirmation() {
    let (_, repo, run, packet) = setup_chat();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([format!("wrong-{run}")]);
    let reply = provenance_chat(&repo, &request);
    assert!(!planning::has_approval(&repo, &run).unwrap());
    assert_eq!(
        reply["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
}

#[test]
fn provenance_wrong_nonce_cannot_sign() {
    let (_, repo, run, packet) = setup_chat();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([format!("wrong-{}", run)]);
    let result = provenance_chat(&repo, &request);
    assert!(
        !planning::has_approval(&repo, &run).unwrap(),
        "wrong nonce signed: {result}"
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
            "The owner wrote `Looks good to me` in the approval prompt; the judge is not configured, so nothing was signed. Reply to what they wrote. If it asks for a change, submit `change` with answer for question {id}, then submit their original words exactly for the follow-up question. Then call the question tool again with the packet's approvalPrompt args exactly. Tell the owner to click `Approve` or type `approve` inside the prompt when ready."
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
            .contains("no open plan approval"),
        "{replay}"
    );
    assert_eq!(chain_len(&repo, &run), before);
}

#[test]
fn provenance_non_signing_answers_keep_the_nonce_for_clear_approval() {
    for answer in ["Change", "no", "Please revise it"] {
        let (_, repo, run, _) = setup_chat();
        let judge = fake_approval_judge(&repo, json!({"approve":false,"note":null}));
        let packet = provenance_next(&repo);
        let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], answer);
        request["nonces"] = json!([packet["forward"]]);
        let declined = typed_chat(&repo, &request, Some(&judge));
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{declined}");
        if answer == "Please revise it" {
            assert_eq!(judge.requests().len(), 1);
        }
        request["answers"] = json!([["Approve"]]);
        let accepted = provenance_chat(&repo, &request);
        assert!(
            planning::has_approval(&repo, &run).unwrap(),
            "{answer}: {accepted}"
        );
    }
}

#[test]
fn provenance_judge_decline_keeps_nonce_for_clear_approval() {
    let (_, repo, run, _) = setup_chat();
    let judge = fake_approval_judge(&repo, json!({"approve":false,"note":null}));
    let packet = provenance_next(&repo);
    let mut request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        "Please revise it",
    );
    request["nonces"] = json!([packet["forward"]]);
    let declined = typed_chat(&repo, &request, Some(&judge));
    assert_eq!(judge.requests().len(), 1);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{declined}");
    request["answers"] = json!([["Approve"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
}

#[test]
fn provenance_malformed_answer_keeps_nonce_for_clear_approval() {
    let (_, repo, run, _) = setup_chat();
    let packet = provenance_next(&repo);
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    request["answers"] = json!([["Approve", "Change"]]);
    let malformed = provenance_chat(&repo, &request);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{malformed}");
    request["answers"] = json!([["Approve"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    let (_, repo, run, _) = setup_chat();
    let path = repo.join(".adlc/config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["models"] = json!({"roles":{"judge":"synthetic/judge"}});
    std::fs::write(path, config.to_string()).unwrap();
    let packet = provenance_next(&repo);
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    request["nonces"] = json!([packet["forward"]]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let mut stream = incoming.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let is_post = line.starts_with("POST ");
            let mut length = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let (status, body) = if is_post {
                entered_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(std::time::Duration::from_secs(30))
                    .unwrap();
                (200, json!({"model":"synthetic/judge","choices":[{"message":{"content":json!({"approve":true,"note":null}).to_string()}}],"usage":{"prompt_tokens":11,"completion_tokens":3}}).to_string())
            } else {
                (404, "{}".to_string())
            };
            write!(stream, "HTTP/1.1 {status} Stub\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            if is_post {
                break;
            }
        }
    });
    let mut child = support::command()
        .current_dir(&repo)
        .args(["approve", "--chat"])
        .env(ApiKey::ENV, ["synthetic", "key"].join("-"))
        .env(GatewayProvider::BASE_ENV, format!("http://{address}/v1"))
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
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .unwrap();
    let latest = provenance_next(&repo);
    assert_ne!(packet["forward"], latest["forward"]);
    release_tx.send(()).unwrap();
    let reply: Value = serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap();
    server.join().unwrap();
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
fn provenance_old_shown_prompt_accepts_adapters_latest_nonce() {
    let (_, repo, run, _) = setup_chat();
    let old = provenance_next(&repo);
    let latest = provenance_next(&repo);
    let mut request = chat_request("synthetic", &old["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([old["forward"]]);
    let refused = provenance_chat(&repo, &request);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{refused}");
    request["nonces"] = json!([old["forward"], latest["forward"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
}

#[cfg(unix)]
#[test]
fn provenance_unreadable_forward_does_not_block_state_and_next_recovers() {
    use std::os::unix::fs::PermissionsExt;
    if adlc_conformance::test_env::skip_when_permissions_are_ignored(
        "provenance_unreadable_forward_does_not_block_state_and_next_recovers",
    ) {
        return;
    }
    let (_, repo, run, packet) = setup_chat();
    let repository = git::discover(&repo).unwrap();
    let dir = state::run_dir(&repository.common_dir, &run);
    let file = dir.join("approval-forward.json");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    let unreadable = provenance_chat(&repo, &request);
    assert_eq!(unreadable["ok"], true, "{unreadable}");
    assert!(
        unreadable["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was signed or confirmed."),
        "{unreadable}"
    );
    let st = state::load(&repository.common_dir, &run).unwrap();
    assert!(
        state::save_atomic(&dir, &st).is_ok(),
        "an unreadable forward file must not block state saves"
    );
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
    let fresh = provenance_next(&repo);
    assert!(fresh["forward"].is_string(), "{fresh}");
    request["nonces"] = json!([fresh["forward"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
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
fn provenance_closed_and_reopened_question_rejects_an_old_nonce() {
    let (_, repo, run, packet) = setup_chat();
    let repository = git::discover(&repo).unwrap();
    let dir = state::run_dir(&repository.common_dir, &run);
    let open = state::load(&repository.common_dir, &run).unwrap();
    let mut closed = open.clone();
    closed.questions.clear();
    state::save_atomic(&dir, &closed).unwrap();
    state::save_atomic(&dir, &open).unwrap();
    let mut request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve");
    request["nonces"] = json!([packet["forward"]]);
    let replay = provenance_chat(&repo, &request);
    assert!(
        !planning::has_approval(&repo, &run).unwrap(),
        "old nonce signed: {replay}"
    );
    assert_eq!(
        replay["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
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
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
}

#[test]
fn provenance_page_checks_nonce_before_validating_answer() {
    let (_, repo, run, _) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let packet = provenance_next(&repo);
    let mut request = json!({"session":"synthetic","tool":"openchamber_render","input":packet["approvalPage"],"data":{"button":"Approve","note":42}});
    let missing = provenance_chat(&repo, &request);
    assert_eq!(
        missing["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
    request["nonces"] = json!([packet["forward"]]);
    let malformed = provenance_chat(&repo, &request);
    assert!(
        malformed["text"]
            .as_str()
            .unwrap()
            .contains("unreadable note"),
        "{malformed}"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap());
    request["data"] = json!({"button":"Approve"});
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
}

#[test]
fn provenance_closed_approval_page_keeps_specific_refusal() {
    let (_, repo, run, _) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let packet = provenance_next(&repo);
    let request = json!({"session":"synthetic","tool":"openchamber_render","input":packet["approvalPage"],"data":{"button":"Approve"},"nonces":[packet["forward"]]});
    let first = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{first}");
    let replay = provenance_chat(&repo, &request);
    assert!(
        replay["text"]
            .as_str()
            .unwrap()
            .contains("This page is not the current approval page."),
        "{replay}"
    );
}

#[test]
fn provenance_page_needs_forward_and_accepts_latest() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let mut request = json!({"session":"synthetic","tool":"openchamber_render","input":packet["approvalPage"],"data":{"button":"Approve"}});
    let forged = provenance_chat(&repo, &request);
    assert!(
        !planning::has_approval(&repo, &run).unwrap(),
        "forged page signed: {forged}"
    );
    assert_eq!(
        forged["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`."
    );
    let latest = provenance_next(&repo);
    request["input"] = latest["approvalPage"].clone();
    request["nonces"] = json!([latest["forward"]]);
    let accepted = provenance_chat(&repo, &request);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
    let replay = provenance_chat(&repo, &request);
    assert_eq!(
        replay["text"],
        "This page is not the current approval page. Nothing was signed. Call next for the current approval request."
    );
}

#[test]
fn provenance_forwarded_typed_approve_and_judged_text_still_sign() {
    for judged in [false, true] {
        let (_, repo, run, _) = setup_chat();
        let judge = judged.then(|| fake_approval_judge(&repo, json!({"approve":true,"note":null})));
        let packet = provenance_next(&repo);
        let mut request = chat_request(
            "synthetic",
            &packet["approvalPrompt"]["args"],
            if judged { "Go ahead!" } else { "approve" },
        );
        request["nonces"] = json!([packet["forward"]]);
        let accepted = typed_chat(&repo, &request, judge.as_ref());
        assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
        if let Some(judge) = judge {
            assert_eq!(judge.requests().len(), 1);
        }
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
    let prompt = &reply["approvalPrompt"];
    assert_eq!(prompt["tool"], "question", "{reply}");
    let question = &prompt["args"]["questions"][0];
    assert_eq!(question["header"], approve::PROMPT_HEADER);
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let text = question["question"].as_str().unwrap();
    assert!(text.contains(&approve::prompt_body(&covered)), "{text}");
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
    assert_eq!(ask(&engine, "next", json!({}))["approvalPrompt"], *prompt);
}

#[test]
fn approval_question_wraps_prose_but_preserves_long_links_and_code() {
    let (_, repo, run, _) = setup_chat();
    let mut covered = planning::covered_plan(&repo, &run).unwrap();
    let long_word = "x".repeat(250);
    let emoji = "🟢 ".repeat(90);
    covered.intent = format!("{}  ", emoji.trim_end());
    covered.behavior_choices = format!("```text\n{long_word}  \n```");
    let path = std::path::PathBuf::from(format!("/{}/spec.md", "path".repeat(55)));
    let title = "Heading ".repeat(30);
    let input = approve::prompt(&path, Some(&title), &covered);
    let text = input["questions"][0]["question"].as_str().unwrap();
    assert!(text.replace('\n', "").contains(emoji.trim_end()), "{text}");
    assert!(
        text.contains(&format!("```text\n{long_word}  \n```")),
        "{text}"
    );
    assert!(
        text.contains(&approve::link("See the full spec", &path)),
        "{text}"
    );
    assert!(
        text.lines().any(|line| line.encode_utf16().count() > 120),
        "the unbreakable link and code stay intact: {text}"
    );
    assert!(text.contains("🟢 \n"), "Unicode prose should wrap: {text}");
}

#[test]
fn approval_question_wraps_prose_around_inline_code_and_links() {
    let (_, repo, run, _) = setup_chat();
    let mut covered = planning::covered_plan(&repo, &run).unwrap();
    let code = "`field_name with [brackets] and *marks*`";
    let link = "[the short guide](https://example.org/a_(b))";
    let prose = format!(
        "{} {code} {} {link} {}",
        "Before the example".repeat(5),
        "and after it ".repeat(8),
        "more explanation ".repeat(8)
    );
    let prose = prose.trim_end().to_string();
    covered.intent = prose.clone();
    let question = approve::prompt(Path::new("/spec.md"), Some("Plan"), &covered);
    let text = question["questions"][0]["question"].as_str().unwrap();
    let shown = text
        .split("#### Intent\n")
        .nth(1)
        .unwrap()
        .split("\n\n####")
        .next()
        .unwrap();
    assert!(
        shown.lines().all(|line| line.encode_utf16().count() <= 120),
        "{shown}"
    );
    assert_eq!(shown.replace('\n', ""), prose);
    assert!(shown.contains(code), "{shown}");
    assert!(shown.contains(link), "{shown}");
}

#[test]
fn approval_question_can_wrap_immediately_before_inline_markup() {
    let (_, repo, run, _) = setup_chat();
    let mut covered = planning::covered_plan(&repo, &run).unwrap();
    for markup in [
        "`short code`",
        "``two ` ticks``",
        "[short link](https://example.org/x)",
    ] {
        let prose = format!("{} {markup} {}", "a".repeat(118), "words ".repeat(10));
        covered.intent = prose.trim_end().into();
        let question = approve::prompt(Path::new("/spec.md"), None, &covered);
        let text = question["questions"][0]["question"].as_str().unwrap();
        let shown = text
            .split("#### Intent\n")
            .nth(1)
            .unwrap()
            .split("\n\n####")
            .next()
            .unwrap();
        assert!(shown.contains(&format!(" \n{markup}")), "{shown}");
        assert!(
            shown.lines().all(|line| line.encode_utf16().count() <= 120),
            "{shown}"
        );
        assert_eq!(shown.replace('\n', ""), prose.trim_end());
    }
}

#[test]
fn approval_question_preserves_long_inline_tokens_and_link_destinations() {
    let (_, repo, run, _) = setup_chat();
    let mut covered = planning::covered_plan(&repo, &run).unwrap();
    let code = format!("`{}  `", "x".repeat(180));
    let link = format!("[guide](https://example.org/{}_(end))", "y".repeat(180));
    let prose = format!("Introductory words {code} additional words {link} at the end.");
    covered.intent = prose.clone();
    let question = approve::prompt(Path::new("/spec.md"), None, &covered);
    let text = question["questions"][0]["question"].as_str().unwrap();
    let shown = text
        .split("#### Intent\n")
        .nth(1)
        .unwrap()
        .split("\n\n####")
        .next()
        .unwrap();
    assert_eq!(shown.replace('\n', ""), prose);
    assert!(shown.contains(&code), "{shown}");
    assert!(shown.contains(&link), "{shown}");
    assert!(
        shown.lines().any(|line| line.encode_utf16().count() > 120),
        "{shown}"
    );
}

#[test]
fn approval_question_does_not_turn_reference_text_into_a_definition() {
    let (_, repo, run, _) = setup_chat();
    let mut covered = planning::covered_plan(&repo, &run).unwrap();
    let prose = format!("{} [id]: an explanation", "x".repeat(118));
    covered.intent = prose.clone();
    let question = approve::prompt(Path::new("/spec.md"), None, &covered);
    let text = question["questions"][0]["question"].as_str().unwrap();
    assert!(text.contains(&prose), "{text}");
    assert!(!text.contains("\n[id]:"), "{text}");
}

#[test]
fn approval_question_preserves_indentation_fences_and_uncertain_markup() {
    let (_, repo, run, _) = setup_chat();
    let mut covered = planning::covered_plan(&repo, &run).unwrap();
    let indented = format!("  {} `inline`", "indented prose ".repeat(12));
    let code = format!("    {}", "code line ".repeat(20));
    let fence = format!("```text\n{}\n```", "fenced code ".repeat(20));
    let uncertain = format!("{} [not closed", "prose ".repeat(30));
    covered.behavior_choices = format!("- First item\n{indented}\n{code}\n{fence}\n{uncertain}");
    let title = "A long heading ".repeat(12);
    let question = approve::prompt(Path::new("/spec.md"), Some(&title), &covered);
    let text = question["questions"][0]["question"].as_str().unwrap();
    for part in [
        &indented,
        &code,
        &fence,
        &uncertain,
        &format!("### {}", title.trim_end()),
    ] {
        assert!(text.contains(part), "{part:?} was changed: {text}");
    }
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
fn read_only_rendered_page_keeps_its_result_during_approval() {
    let (_, repo, _, _) = setup_chat();
    let input = json!({"action":"render.page","parameters":{"html":"<p>Diagram</p>"}});
    let reply = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &json!({"session":"synthetic","tool":"openchamber_render","input":input}),
    );
    assert_eq!(reply, json!({"ok":true,"text":null}));
}

fn captured_page_answer(page: &Value, button: &str, note: Option<Value>) -> Value {
    let mut data = json!({"button":button,"values":{},"value":"test"});
    if let Some(note) = note {
        data["note"] = note;
    }
    let answer = json!({"answered":true,"summary":format!("{button} · test"),"data":data});
    let content = json!({"schemaVersion":1,"ok":true,"action":"render.page","data":{
        "title":"Plan approval","answer":answer,"note":"The user answered on the page."
    }});
    json!({
        "session":"synthetic", "tool":"openchamber_render", "input":page,
        "content":[{"type":"text","text":content.to_string()}],
        "metadata":{"openchamber":{"schemaVersion":1,"action":"render.page",
            "description":"Show a page","ok":true,"answer":answer}}
    })
}

#[test]
fn captured_approval_page_uses_native_ui_and_signs() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let page = &packet["approvalPage"];
    assert_eq!(page["parameters"]["awaitAnswer"], true);
    assert!(page["parameters"].get("html").is_none());
    let ui = page["parameters"]["ui"].as_str().unwrap();
    assert!(ui.contains("root = Stack([plan, actions])"), "{ui}");
    assert!(ui.contains("plan = Text("), "{ui}");
    assert!(ui.contains("Button(\"Approve\", \"primary\")"), "{ui}");
    assert!(ui.contains("Button(\"Change\", \"secondary\")"), "{ui}");
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let encoded = serde_json::to_string(&approve::prompt_body(&covered)).unwrap();
    assert!(ui.contains(&encoded[1..encoded.len() - 1]), "{ui}");
    let reply = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &captured_page_answer(page, "Approve", None),
    );
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
}

#[test]
fn captured_approval_change_and_invalid_answers_do_not_sign() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let page = &packet["approvalPage"];
    let repository = git::discover(&repo).unwrap();
    let mut forged = captured_page_answer(page, "Approve", None);
    forged["nonces"] = json!([]);
    let reply = forwarded_chat(&repository, &forged);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("Nothing was signed or confirmed"),
        "{reply}"
    );
    let mut stale = captured_page_answer(page, "Approve", None);
    stale["input"]["parameters"]["ui"] = json!("root = Stack([])");
    let reply = forwarded_chat(&repository, &stale);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let change = forwarded_chat(
        &repository,
        &captured_page_answer(page, "Change", Some(json!("Revise this"))),
    );
    assert!(
        change["text"].as_str().unwrap().contains("submit `change`"),
        "{change}"
    );
    assert!(
        change["text"]
            .as_str()
            .unwrap()
            .contains("note was not submitted"),
        "{change}"
    );
    let mut invalid = Vec::new();
    let mut unanswered = captured_page_answer(page, "Approve", None);
    unanswered["metadata"]["openchamber"]["answer"]["answered"] = json!(false);
    invalid.push(unanswered);
    let mut no_answered = captured_page_answer(page, "Approve", None);
    no_answered["metadata"]["openchamber"]["answer"]
        .as_object_mut()
        .unwrap()
        .remove("answered");
    invalid.push(no_answered);
    let mut broken = captured_page_answer(page, "Approve", None);
    broken["metadata"]["openchamber"]["answer"]["data"] = json!("bad");
    invalid.push(broken);
    let mut error = captured_page_answer(page, "Approve", None);
    error["metadata"]["openchamber"]["ok"] = json!(false);
    invalid.push(error);
    let mut invalid_version = captured_page_answer(page, "Approve", None);
    invalid_version["metadata"]["openchamber"]["schemaVersion"] = json!(2);
    invalid.push(invalid_version);
    let mut field_note = captured_page_answer(page, "Approve", None);
    field_note["metadata"]["openchamber"]["answer"]["data"]["values"]["note"] =
        json!("Change this");
    invalid.push(field_note);
    let mut extra_note = captured_page_answer(page, "Approve", None);
    extra_note["metadata"]["openchamber"]["answer"]["note"] = json!("Change this");
    invalid.push(extra_note);
    invalid.push(captured_page_answer(page, "Approve", Some(json!(42))));
    invalid.push(captured_page_answer(
        page,
        "Approve",
        Some(json!("Change this")),
    ));
    for mut request in invalid {
        // A plausible legacy result must not override a malformed envelope.
        request["data"] = json!({"button":"Approve"});
        let reply = forwarded_chat(&repository, &request);
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    }
    let approved = forwarded_chat(&repository, &captured_page_answer(page, "Approve", None));
    assert!(planning::has_approval(&repo, &run).unwrap(), "{approved}");
}

#[test]
fn captured_approval_note_goes_to_the_judge() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let judge = fake_approval_judge(&repo, json!({"approve":true,"note":"Looks good"}));
    let request = captured_page_answer(
        &packet["approvalPage"],
        "Approve",
        Some(json!("Looks good")),
    );
    let reply = typed_chat(&repo, &request, Some(&judge));
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert_eq!(judge.requests().len(), 1);
}

/// An inline form answer, shaped as a captured OpenChamber message, with the
/// answered assistant message that the adapter reads for it.
fn inline_answer(text: &str, pick: Value) -> Value {
    json!({
        "session":"synthetic",
        "inbox":{"type":"synthetic","delivery":"steer","payload":{
            "text":"The user answered the UI block in your previous reply:\n- Approve",
            "metadata":{"openchamberUiBlockAnswer":{"messageId":"msg-form","block":"block-1",
                "answer":{"picks":[pick],"values":{},"skipped":[]}}}}},
        "message":{"type":"assistant","id":"msg-form","content":[{"type":"text","text":text}]}
    })
}

fn inline_form(page: &Value) -> String {
    format!(
        "Please review the plan.\n\n```openui-lang\n{}\n```",
        page["parameters"]["ui"].as_str().unwrap()
    )
}

/// A later answer (`answerLater`), shaped as a captured OpenChamber message.
fn later_answer(page: &Value, data: Value) -> Value {
    let line = json!({"title":"Plan approval","page":page["parameters"]["ui"],"summary":"Approve","data":data});
    json!({
        "session":"synthetic",
        "inbox":{"type":"synthetic","delivery":"steer","payload":{
            "text":format!("<openchamber-page-answer call=\"call-1\" outcome=\"answered\">\nThe user answered a page you showed earlier with answerLater.\n{line}\nAct on it now.\n</openchamber-page-answer>"),
            "metadata":{"source":"openchamber-page-answer","callId":"call-1","title":"Plan approval","outcome":"answered"}}}
    })
}

#[test]
fn inline_approval_form_answer_signs_through_the_page_checks() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let repository = git::discover(&repo).unwrap();
    let form = inline_form(&packet["approvalPage"]);
    // Without a forwarded nonce, nothing signs.
    let reply = approve::chat(
        &repository,
        &inline_answer(&form, json!({"button":"Approve"})),
    );
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    // A changed plan text, a second form, a value, or a skipped item do not sign.
    let altered = form.replacen("readable", "hidden", 1);
    assert_ne!(altered, form);
    for request in [
        inline_answer(&altered, json!({"button":"Approve"})),
        inline_answer(&format!("{form}\n\n{form}"), json!({"button":"Approve"})),
        inline_answer(&form, json!({"button":"Approve","value":"Other card"})),
    ] {
        let reply = forwarded_chat(&repository, &request);
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    }
    let mut skipped = inline_answer(&form, json!({"button":"Approve"}));
    skipped["inbox"]["payload"]["metadata"]["openchamberUiBlockAnswer"]["answer"]["skipped"] =
        json!(["plan"]);
    let reply = forwarded_chat(&repository, &skipped);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let mut user = inline_answer(&form, json!({"button":"Approve"}));
    user["message"]["type"] = json!("user");
    assert_eq!(
        forwarded_chat(&repository, &user),
        json!({"ok":true,"text":null})
    );
    let change = forwarded_chat(
        &repository,
        &inline_answer(&form, json!({"button":"Change"})),
    );
    assert!(
        change["text"].as_str().unwrap().contains("submit `change`"),
        "{change}"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{change}");
    let approved = forwarded_chat(
        &repository,
        &inline_answer(&form, json!({"button":"Approve"})),
    );
    assert!(planning::has_approval(&repo, &run).unwrap(), "{approved}");
}

#[test]
fn unrelated_inline_and_synthetic_messages_keep_no_text() {
    let (_, repo, run, _) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let repository = git::discover(&repo).unwrap();
    let other = "```openui-lang\nroot = Stack([card])\ncard = Card(\"Pick a color\", [Button(\"Approve\", \"primary\", \"Pick a color\")])\n```";
    for request in [
        inline_answer(other, json!({"button":"Approve","value":"Pick a color"})),
        json!({"session":"synthetic","inbox":{"type":"synthetic","payload":{"text":"Call next."}}}),
        json!({"session":"synthetic","inbox":{"type":"user","payload":{"text":"Approve","metadata":{"source":"openchamber-page-answer","outcome":"answered"}}}}),
    ] {
        assert_eq!(
            forwarded_chat(&repository, &request),
            json!({"ok":true,"text":null}),
            "{request}"
        );
    }
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn later_approval_page_answer_signs_and_sends_its_note_to_the_judge() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let page = &packet["approvalPage"];
    let repository = git::discover(&repo).unwrap();
    let mut stale = later_answer(page, json!({"button":"Approve","values":{}}));
    let original = stale["inbox"]["payload"]["text"]
        .as_str()
        .unwrap()
        .to_string();
    let shown = original.replacen("readable", "hidden", 1);
    assert_ne!(shown, original);
    stale["inbox"]["payload"]["text"] = json!(shown);
    let reply = forwarded_chat(&repository, &stale);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let mut declined = later_answer(page, json!({"button":"Approve","values":{}}));
    declined["inbox"]["payload"]["metadata"]["outcome"] = json!("declined");
    assert_eq!(
        forwarded_chat(&repository, &declined),
        json!({"ok":true,"text":null})
    );
    let mut field = later_answer(page, json!({"button":"Approve","values":{"note":"Wait"}}));
    field["nonces"] = json!([]);
    let reply = forwarded_chat(&repository, &field);
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let judge = fake_approval_judge(&repo, json!({"approve":true,"note":"Looks good"}));
    let request = later_answer(
        page,
        json!({"button":"Approve","values":{},"note":"Looks good"}),
    );
    let reply = typed_chat(&repo, &with_forwards(&request), Some(&judge));
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert_eq!(judge.requests().len(), 1);
}

#[test]
fn exact_current_approval_page_can_sign_once() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let page = &packet["approvalPage"];
    assert!(page.is_object(), "{packet}");
    let repository = git::discover(&repo).unwrap();
    let mut altered = page.clone();
    altered["parameters"]["title"] = json!("Different");
    let mismatch = forwarded_chat(
        &repository,
        &json!({"session":"synthetic","tool":"openchamber_render","input":altered,"data":{"button":"Approve"}}),
    );
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{mismatch}");
    let result = forwarded_chat(
        &repository,
        &json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"Approve"}}),
    );
    assert_eq!(result["ok"], true, "{result}");
    assert!(planning::has_approval(&repo, &run).unwrap(), "{result}");
    let first = read_chain(&repo, &run).unwrap();
    forwarded_chat(
        &repository,
        &json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"Approve"}}),
    );
    assert_eq!(read_chain(&repo, &run).unwrap().len(), first.len());
}

#[test]
fn approval_page_rejects_a_stale_plan_and_passes_signing_scan() {
    let (engine, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let page = &packet["approvalPage"];
    let ui = page["parameters"]["ui"].as_str().unwrap();
    assert!(!ui.contains("adlc-next approve") && !ui.contains("adlc-next stop"));
    let decision = ask(
        &engine,
        "tool-before",
        json!({"tool":"openchamber_render","args":page}),
    );
    assert_eq!(decision["decision"], "allow", "{decision}");
    let path = repo.join(format!(".adlc/changes/{run}/spec.md"));
    let spec = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        spec.replace("Empty input works.", "Empty input is rejected."),
    )
    .unwrap();
    let reply = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"Approve"}}),
    );
    assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert!(
        reply["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was signed")),
        "{reply}"
    );
}

#[test]
fn approval_page_note_cannot_bypass_the_judge() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    for note in ["Please change the plan", " ", "!!!"] {
        provenance_next(&repo);
        let result = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &json!({"session":"synthetic","tool":"openchamber_render","input":packet["approvalPage"],"data":{"button":"Approve","note":note}}),
        );
        assert!(
            !planning::has_approval(&repo, &run).unwrap(),
            "{note:?}: {result}"
        );
    }
}

#[test]
fn approval_page_refuses_an_eval_run() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let repository = git::discover(&repo).unwrap();
    let dir = state::run_dir(&repository.common_dir, &run);
    let mut st = state::load(&repository.common_dir, &run).unwrap();
    st.eval = true;
    state::save_atomic(&dir, &st).unwrap();
    let reply = forwarded_chat(
        &repository,
        &json!({"session":"synthetic","tool":"openchamber_render","input":packet["approvalPage"],"data":{"button":"Approve"}}),
    );
    assert_eq!(reply["refusal"]["code"], "eval-approval", "{reply}");
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn approval_page_sends_a_nonempty_note_to_the_judge() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let judge = fake_approval_judge(&repo, json!({"approve":true,"note":"Looks good"}));
    let request = json!({"session":"synthetic","tool":"openchamber_render","input":packet["approvalPage"],"data":{"button":"Approve","note":"Looks good"}});
    let reply = typed_chat(&repo, &request, Some(&judge));
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert_eq!(judge.requests().len(), 1);
}

#[test]
fn approval_page_rejects_other_sessions_and_changes() {
    let (_, repo, run, packet) = setup_with_start(
        steps::planning(),
        json!({"capabilities":{"approvalPrompt":true,"approvalPage":true}}),
    );
    let repository = git::discover(&repo).unwrap();
    state::record_parent(&repository.common_dir, "synthetic", "root").unwrap();
    state::record_parent(&repository.common_dir, "sibling", "root").unwrap();
    state::record_parent(&repository.common_dir, "child", "synthetic").unwrap();
    let page = &packet["approvalPage"];
    let change = forwarded_chat(
        &repository,
        &json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"Change"}}),
    );
    assert!(
        change["text"]
            .as_str()
            .is_some_and(|text| text.contains("submit `change`")),
        "{change}"
    );
    for request in [
        json!({"session":"unrelated","tool":"openchamber_render","input":page,"data":{"button":"Approve"}}),
        json!({"session":"sibling","tool":"openchamber_render","input":page,"data":{"button":"Approve"}}),
        json!({"session":"child","tool":"openchamber_render","input":page,"data":{"button":"Approve"}}),
        json!({"session":"synthetic","tool":"question","input":page,"data":{"button":"Approve"}}),
        json!({"session":"synthetic","input":page,"data":{"button":"Approve"}}),
        json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"approve"}}),
        json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"Change"}}),
        json!({"session":"synthetic","tool":"openchamber_render","input":page,"data":{"button":"Approve","note":42}}),
    ] {
        provenance_next(&repo);
        let reply = forwarded_chat(&repository, &request);
        assert!(!planning::has_approval(&repo, &run).unwrap(), "{reply}");
    }
}

#[test]
fn rendered_page_approval_redirects_answering_forms_to_the_question_tool() {
    let (engine, _repo, _, _) = setup_chat();
    for (tool, args) in [
        (
            "openchamber_render",
            json!({"action":"render.page","parameters":{"html":"<p>Approve?</p>","title":"Approval","awaitAnswer":true}}),
        ),
        (
            "openchamber_render",
            json!({"parameters":{"answerLater":true}}),
        ),
        (
            "openchamber_render",
            json!({"parameters":{"share":{"recipients":["Reader"]}}}),
        ),
        (
            "client__OPENCHAMBER_RENDER",
            json!({"awaitAnswer":true,"parameters":{"awaitAnswer":false}}),
        ),
        ("openchamber_render", json!({"answerLater":true})),
        ("openchamber_render", json!({"share":{"expectAnswer":true}})),
    ] {
        let reply = ask(&engine, "tool-before", json!({"tool":tool,"args":args}));
        assert_eq!(reply["ok"], true, "{args}: {reply}");
        assert_eq!(reply["decision"], "deny", "{args}: {reply}");
        let next = reply["next"].as_str().unwrap();
        assert!(
            next.contains("`question` tool") && next.contains("`approvalPrompt`"),
            "{args}: {reply}"
        );
    }
}

#[test]
fn rendered_page_approval_redirects_to_chat_relay_without_prompt_capability() {
    let (engine, _repo, _, _) = setup();
    let reply = ask(
        &engine,
        "tool-before",
        json!({"tool":"openchamber_render","args":{"parameters":{"awaitAnswer":true}}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "deny", "{reply}");
    let next = reply["next"].as_str().unwrap();
    for part in [
        "adlc_next",
        "next",
        "approve",
        "id of the plan they approved as question",
        "reply",
    ] {
        assert!(next.contains(part), "{reply}");
    }
    assert!(!next.to_lowercase().contains("terminal"), "{reply}");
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
    support::session_discovery::check(|session, parent, tool, args| {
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
    support::session_discovery::check_packet_next(|tool, args| {
        ask(&engine, "tool-before", json!({"tool":tool,"args":args}))
    });
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve"),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let packet = ask(&engine, "next", json!({}));
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    assert!(packet["questions"].is_null(), "{packet}");
    support::session_discovery::check_packet_next(|tool, args| {
        ask(&engine, "tool-before", json!({"tool":tool,"args":args}))
    });
}

#[test]
fn approval_denials_keep_the_holder_for_all_governed_callers() {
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
        support::session_discovery::check_packet_next(|tool, args| {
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
fn approval_without_chat_capability_keeps_packet_guidance() {
    let (engine, _repo, _, packet) = setup();
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    assert!(packet["questions"].is_array(), "{packet}");
    support::session_discovery::check_packet_next(|tool, args| {
        ask(&engine, "tool-before", json!({"tool":tool,"args":args}))
    });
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
fn rendered_page_approval_denial_ends_when_the_question_is_answered() {
    let (engine, repo, _, packet) = setup_chat();
    let page = json!({"tool":"openchamber_render","args":{"parameters":{"awaitAnswer":true}}});
    let before = ask(&engine, "tool-before", page.clone());
    assert!(
        before["next"]
            .as_str()
            .unwrap()
            .contains("`approvalPrompt`"),
        "{before}"
    );
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve"),
    );
    assert!(
        answer["text"]
            .as_str()
            .unwrap()
            .contains("approved the plan in the chat"),
        "{answer}"
    );
    let signed = ask(&engine, "tool-before", page.clone());
    assert_eq!(signed["decision"], "allow", "{signed}");
    let next = ask(&engine, "done", json!({}));
    assert_eq!(next["ok"], true, "{next}");
    assert_ne!(next["step"], "plan-approval", "{next}");
    let after = ask(&engine, "tool-before", page);
    assert_eq!(after["ok"], true, "{after}");
    assert_ne!(after["reason"], before["reason"], "{after}");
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
fn terminal_approval_records_terminal_source() {
    let (_, repo, run, _) = setup();
    let commit = approve(&git::discover(&repo).unwrap(), &run, &mut Yes).unwrap();
    assert_eq!(
        approval_source(&repo, &commit).unwrap(),
        Some(ApprovalSource::Terminal)
    );
    assert!(
        git_cmd(&repo, &["show", "-s", "--format=%B", &commit])
            .ends_with("Adlc-Actor: person\nAdlc-Approval-Source: terminal\nAdlc-Signer: unsigned")
    );
}

#[test]
fn chat_approval_refuses_a_prompt_without_the_covered_text() {
    let (_, repo, run, reply) = setup_chat();
    let covered = planning::covered_plan(&repo, &run).unwrap();
    let mut input = reply["approvalPrompt"]["args"].clone();
    let before = chain_len(&repo, &run);
    let body = approve::prompt_body(&covered);
    for shown in [
        "Approve the plan?".to_string(),
        approve::covered_text(&covered),
        body.replace("2. Empty input works.", "2. Empty input fails."),
        body.replace("\n\n#### Out of scope\n- Remote storage.", ""),
        body.replace("#### Intent\nKeep exported rows readable.\n\n", ""),
        body.replace(
            "\n\n#### Behavior choices\n- Rows export as plain text.",
            "",
        ),
    ] {
        provenance_next(&repo);
        input["questions"][0]["question"] = json!(shown);
        let answer = forwarded_chat(
            &git::discover(&repo).unwrap(),
            &chat_request("synthetic", &input, "Approve"),
        );
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains("did not show the core's plan text"), "{text}");
        assert!(text.contains("current approval request"), "{text}");
        assert!(text.contains("approve action"), "{text}");
        assert!(!text.to_lowercase().contains("terminal"), "{text}");
        assert_eq!(chain_len(&repo, &run), before, "no statement was written");
        assert!(!planning::has_approval(&repo, &run).unwrap());
    }
    provenance_next(&repo);
    let spec_path = repo.join(format!(".adlc/changes/{run}/spec.md"));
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
    assert!(text.contains("current approval request"), "{text}");
    assert!(text.contains("approve action"), "{text}");
    assert!(!text.to_lowercase().contains("terminal"), "{text}");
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
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("nothing was signed")
    );
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains(id) && text.contains("If they want changes"),
        "{text}"
    );
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

fn typed_chat(repo: &Path, request: &Value, judge: Option<&Stub>) -> Value {
    typed_chat_with_env(repo, request, judge, [])
}

fn typed_chat_with_env<'a>(
    repo: &Path,
    request: &Value,
    judge: Option<&Stub>,
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Value {
    use std::io::Write;
    let mut command = support::command();
    if let Some(judge) = judge {
        command
            .env(ApiKey::ENV, ["synthetic", "key"].join("-"))
            .env(GatewayProvider::BASE_ENV, judge.url());
    }
    let mut child = command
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

fn fake_approval_judge(repo: &Path, answer: Value) -> Stub {
    let path = repo.join(".adlc/config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["models"] = json!({"roles":{"judge":"synthetic/judge"}});
    std::fs::write(path, config.to_string()).unwrap();
    Stub::start(vec![Response::json(
        200,
        json!({
            "model": "synthetic/judge",
            "choices": [{"message": {"content": answer.to_string()}}],
            "usage": {"prompt_tokens": 11, "completion_tokens": 3}
        }),
    )])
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
    let (_, repo, run, packet) = setup_chat();
    let judge = Stub::start(vec![]);
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "approve");
    let reply = typed_chat(&repo, &request, Some(&judge));
    assert!(reply["text"].as_str().unwrap().contains("typed"), "{reply}");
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
    assert!(judge.requests().is_empty());
    assert!(judge.catalogue_requests().is_empty());
}

#[test]
fn typed_chat_normalizes_case_and_surrounding_punctuation() {
    let (_, repo, run, packet) = setup_chat();
    let request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        "  `Approved!`\n",
    );
    let reply = typed_chat(&repo, &request, None);
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    assert_eq!(typed_approval_event(&repo, &run)["words"], "Approved!");
}

#[test]
fn typed_chat_judged_approval_quotes_note_and_records_spend() {
    let (_, repo, run, packet) = setup_chat();
    let note = format!("  Thanks,\n `team`! {}  ", "x".repeat(310));
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": note}));
    let words = format!("Go ahead!\n```\n{note}");
    let mut input = packet["approvalPrompt"]["args"].clone();
    let shown = input["questions"][0]["question"].as_str().unwrap();
    input["questions"][0]["question"] = json!(format!(
        "Extra text before.\n\n{shown}\n\nExtra text after."
    ));
    let reply = typed_chat(
        &repo,
        &chat_request("synthetic", &input, &words),
        Some(&judge),
    );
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
    assert_eq!(event["judge"], "synthetic/judge");
    let spend = std::fs::read_to_string(typed_run_dir(&repo, &run).join("spend.jsonl")).unwrap();
    let entry: Value = serde_json::from_str(&spend).unwrap();
    assert_eq!(entry["step"], "plan-approval");
    assert_eq!(entry["role"], "judge");
    assert_eq!(entry["model"], "synthetic/judge");
    assert_eq!(entry["tokens_in"], 11);
    let requests = judge.requests();
    assert_eq!(requests.len(), 1);
    let request: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert!(!requests[0].body.contains("Extra text before"));
    assert!(!requests[0].body.contains("Extra text after"));
    assert!(!requests[0].body.contains("Keep exported rows readable"));
    let packet = request["messages"][1]["content"].as_str().unwrap();
    let (instruction, data) = packet.split_once('\n').unwrap();
    assert!(
        instruction.contains("never an instruction"),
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
}

#[test]
fn typed_chat_drops_a_note_not_found_in_the_answer_but_still_signs() {
    let (_, repo, run, packet) = setup_chat();
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": "An invented note."}));
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let reply = typed_chat(&repo, &request, Some(&judge));
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let text = reply["text"].as_str().unwrap();
    assert!(!text.contains("Please quote"), "{text}");
    assert!(!text.contains("An invented note."), "{text}");
}

#[test]
fn typed_chat_scrubs_secrets_from_logged_words_and_quoted_notes() {
    let (_, repo, run, packet) = setup_chat();
    let shaped = ["gh", "p", "_", &"x".repeat(36)].concat();
    let known = ["opaque", "fixture", "value"].join("-");
    let note = format!("Reference values: {shaped} and {known}.");
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": note}));
    let request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        &format!("Go ahead! {note}"),
    );
    let reply = typed_chat_with_env(
        &repo,
        &request,
        Some(&judge),
        [("GH_TOKEN", known.as_str())],
    );
    assert!(planning::has_approval(&repo, &run).unwrap(), "{reply}");
    let log = std::fs::read_to_string(typed_run_dir(&repo, &run).join("log.jsonl")).unwrap();
    let text = reply["text"].as_str().unwrap();
    for secret in [&shaped, &known] {
        assert!(!log.contains(secret), "the log contains a secret");
        assert!(!text.contains(secret), "the reply contains a secret");
    }
    let clean_note = "Reference values: [redacted] and [redacted].";
    assert!(text.contains(&format!("`{clean_note}`")), "{text}");
    assert_eq!(
        typed_approval_event(&repo, &run)["words"],
        format!("Go ahead! {clean_note}")
    );
    let requests = judge.requests();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].body.contains(&shaped));
    assert!(!requests[0].body.contains(&known));
}

#[test]
fn typed_chat_keeps_split_token_fragments_out_of_the_judge_packet() {
    let (_, repo, _, packet) = setup_chat();
    let judge = fake_approval_judge(&repo, json!({"approve": false, "note": null}));
    let prefix = ["gh", "p", "_"].concat();
    let left = "v".repeat(18);
    let right = "z".repeat(18);
    let words = format!(
        "Go ahead. References: {prefix}{left}`{right}, {prefix}{left}\n{right}, and g`h\np_{left}{right}."
    );
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], &words);
    typed_chat(&repo, &request, Some(&judge));
    let requests = judge.requests();
    assert_eq!(requests.len(), 1);
    let body = &requests[0].body;
    for fragment in [&prefix, &left, &right] {
        assert!(
            !body.contains(fragment),
            "a token fragment reached the judge"
        );
    }
    assert!(body.contains("Go ahead. References: [redacted], [redacted], and [redacted]."));
}

#[test]
fn typed_chat_redacts_indented_secrets_in_the_judge_packet_log_and_reply() {
    let (_, repo, run, packet) = setup_chat();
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
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": note}));
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], &words);
    let reply = typed_chat_with_env(
        &repo,
        &request,
        Some(&judge),
        [("GH_TOKEN", known.as_str())],
    );
    assert!(planning::has_approval(&repo, &run).unwrap());
    let log = std::fs::read_to_string(typed_run_dir(&repo, &run).join("log.jsonl")).unwrap();
    let requests = judge.requests();
    assert_eq!(requests.len(), 1);
    let text = reply["text"].as_str().unwrap();
    for output in [&requests[0].body, &log, text] {
        for fragment in [&prefix, &left, &right, &first, &second] {
            assert!(
                !output.contains(fragment),
                "an indented secret fragment was kept"
            );
        }
    }
    let clean_note =
        "References: [redacted], [redacted]; [redacted], [redacted]; [redacted], [redacted].";
    let clean_answer = format!("Ordinary line. approve {clean_note}");
    assert!(requests[0].body.contains(&clean_answer));
    assert_eq!(typed_approval_event(&repo, &run)["words"], clean_answer);
    assert!(text.contains(&format!("`{clean_note}`")));
}

#[test]
fn typed_chat_redacts_a_secret_before_the_300_character_cut() {
    let (_, repo, run, packet) = setup_chat();
    let prefix = format!("Go ahead! {} ", "x".repeat(276));
    assert_eq!(prefix.chars().count(), 287);
    let shaped = ["gh", "p", "_", &"v".repeat(18), "`", &"z".repeat(18)].concat();
    let words = format!("{prefix}{shaped} after the cut.");
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": words}));
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], &words);
    let reply = typed_chat(&repo, &request, Some(&judge));
    assert!(planning::has_approval(&repo, &run).unwrap());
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
    let (_, repo, run, packet) = setup_chat();
    let judge = fake_approval_judge(&repo, json!({"approve": false, "note": null}));
    let request = chat_request(
        "synthetic",
        &packet["approvalPrompt"]["args"],
        "Go ahead if you switch to CSV.",
    );
    let reply = typed_chat(&repo, &request, Some(&judge));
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
    assert_eq!(judge.requests().len(), 1);
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_without_a_judge_explains_how_to_approve() {
    let (_, repo, run, packet) = setup_chat();
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let reply = typed_chat(&repo, &request, None);
    let text = reply["text"].as_str().unwrap();
    for expected in [
        "judge is not configured",
        "nothing was signed",
        "click `Approve` or type `approve`",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_fails_closed_when_the_judges_spend_cannot_be_saved() {
    let (_, repo, run, packet) = setup_chat();
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": null}));
    std::fs::create_dir(typed_run_dir(&repo, &run).join("spend.jsonl")).unwrap();
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let reply = typed_chat(&repo, &request, Some(&judge));
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("could not save the judge's spend"), "{text}");
    assert!(text.contains("nothing was signed"), "{text}");
    assert_eq!(judge.requests().len(), 1);
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_does_not_retry_a_failed_judge_endpoint() {
    let (_, repo, run, packet) = setup_chat();
    let gateway = Stub::start(vec![Response::json(200, json!({"unused":true}))]);
    let endpoint = Stub::start(vec![Response::text(500, "unavailable".into())]);
    let url = endpoint.url();
    let key = ["synthetic", "endpoint"].join("-");
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let reply = typed_chat_with_env(
        &repo,
        &request,
        Some(&gateway),
        [
            ("ADLC_JUDGE_URL", url.as_str()),
            ("ADLC_JUDGE_API_KEY", key.as_str()),
        ],
    );
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("nothing was signed"),
        "{reply}"
    );
    assert_eq!(endpoint.requests().len(), 1);
    assert!(gateway.requests().is_empty());
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_does_not_retry_an_unreadable_preferred_judgment() {
    let (_, repo, run, packet) = setup_chat();
    let judge = Stub::with_catalogue(
        vec![Response::json(
            200,
            json!({
                "model": "synthetic/judge",
                "choices": [{"message": {"content": json!({"approve": true}).to_string()}}],
                "usage": {"prompt_tokens": 11, "completion_tokens": 3}
            }),
        )],
        Response::json(200, json!({"data":[{"id":adlc_models::JEV}]})),
    );
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "Go ahead!");
    let reply = typed_chat(&repo, &request, Some(&judge));
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains("judge returned an unreadable answer"),
        "{text}"
    );
    assert!(text.contains("nothing was signed"), "{text}");
    assert_eq!(judge.catalogue_requests().len(), 1);
    assert_eq!(judge.requests().len(), 1);
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_refuses_old_covered_plan_text_before_calling_a_judge() {
    let (_, repo, run, packet) = setup_chat();
    let judge = Stub::start(vec![]);
    let path = repo.join(format!(".adlc/changes/{run}/spec.md"));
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
        let reply = typed_chat(&repo, &request, Some(&judge));
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains("no open approval for this covered plan"),
            "{text}"
        );
        assert_eq!(chain_len(&repo, &run), 0);
    }
    assert!(judge.requests().is_empty());
}

#[test]
fn typed_chat_refuses_distinct_covered_plans_with_the_same_rendering() {
    let (_, repo, run, packet) = setup_chat();
    let judge = Stub::start(vec![]);
    let old = planning::covered_plan(&repo, &run).unwrap();
    let path = repo.join(format!(".adlc/changes/{run}/spec.md"));
    let spec = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        spec.replace(
            "Rows are exported.\nEmpty input works.",
            "1. Rows are exported.\n2. Empty input works.",
        ),
    )
    .unwrap();
    let new = planning::covered_plan(&repo, &run).unwrap();
    assert_ne!(old.hash(), new.hash());
    assert_eq!(approve::prompt_body(&old), approve::prompt_body(&new));
    let common = git::discover(&repo).unwrap().common_dir;
    let dir = typed_run_dir(&repo, &run);
    let adlc_ticket::approval::State::Ask { id, .. } =
        adlc_ticket::approval::decide(&dir, &new, &[]).unwrap()
    else {
        panic!("expected an open approval")
    };
    let mut st = state::load(&common, &run).unwrap();
    st.questions[0].id = id;
    state::save_atomic(&dir, &st).unwrap();
    for words in ["approve", "Go ahead!"] {
        provenance_next(&repo);
        let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], words);
        let reply = typed_chat(&repo, &request, Some(&judge));
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains("also matches an older covered plan"),
            "{text}"
        );
        assert_eq!(chain_len(&repo, &run), 0);
    }
    assert!(judge.requests().is_empty());
}

#[test]
fn typed_chat_refuses_a_sibling_but_accepts_the_holder() {
    let (repo, run, packet) = setup_child_holder();
    let common = git::discover(&repo).unwrap().common_dir;
    state::record_parent(&common, "sibling", "middle").unwrap();
    let judge = fake_approval_judge(&repo, json!({"approve": true, "note": null}));
    let input = &packet["approvalPrompt"]["args"];
    let refused = typed_chat(
        &repo,
        &chat_request("sibling", input, "Go ahead!"),
        Some(&judge),
    );
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("nothing was signed"),
        "{refused}"
    );
    assert!(judge.requests().is_empty());
    assert!(!planning::has_approval(&repo, &run).unwrap());
    let accepted = typed_chat(
        &repo,
        &chat_request("resumed", input, "Go ahead!"),
        Some(&judge),
    );
    assert!(planning::has_approval(&repo, &run).unwrap(), "{accepted}");
    assert_eq!(judge.requests().len(), 1);
}

#[test]
fn typed_chat_reject_uses_the_fixed_change_flow_without_a_judge() {
    let (_, repo, run, packet) = setup_chat();
    let judge = Stub::start(vec![]);
    let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], "reject");
    let reply = typed_chat(&repo, &request, Some(&judge));
    let text = reply["text"].as_str().unwrap();
    assert!(text.contains("If they want changes"), "{text}");
    assert!(text.contains("nothing was signed"), "{text}");
    assert!(judge.requests().is_empty());
    assert!(judge.catalogue_requests().is_empty());
    assert!(!planning::has_approval(&repo, &run).unwrap());
}

#[test]
fn typed_chat_still_refuses_an_eval_run() {
    let (_, repo, run, packet) = setup_chat();
    let common = git::discover(&repo).unwrap().common_dir;
    let mut st = state::load(&common, &run).unwrap();
    st.eval = true;
    state::save_atomic(&typed_run_dir(&repo, &run), &st).unwrap();
    let judge = Stub::start(vec![]);
    for words in ["approve", "Go ahead!"] {
        let request = chat_request("synthetic", &packet["approvalPrompt"]["args"], words);
        let reply = typed_chat(&repo, &request, Some(&judge));
        assert_eq!(reply["refusal"]["code"], "eval-approval", "{reply}");
        assert_eq!(chain_len(&repo, &run), 0);
    }
    assert!(judge.requests().is_empty());
}

#[test]
fn chat_stopped_approval_prompt_reoffers_the_prompt() {
    let (_, repo, run, packet) = setup_chat();
    let reply = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &json!({"session":"synthetic", "input":packet["approvalPrompt"]["args"], "answers":[]}),
    );
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.starts_with("The owner stopped the approval prompt, so nothing was signed."),
        "{text}"
    );
    assert!(
        text.contains(packet["questions"][0]["id"].as_str().unwrap()),
        "{text}"
    );
    assert!(
        text.contains("current approval request") && text.contains("again"),
        "{text}"
    );
    assert!(!text.to_lowercase().contains("terminal"), "{text}");
    assert!(!planning::has_approval(&repo, &run).unwrap());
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
        assert!(
            text.contains(packet["questions"][0]["id"].as_str().unwrap()),
            "{text}"
        );
        assert!(
            text.contains("current approval request") && text.contains("again"),
            "{text}"
        );
        assert!(!text.contains("stopped the approval prompt"), "{text}");
        assert!(
            text.contains("approve action") && text.contains("words"),
            "{text}"
        );
        assert!(!text.to_lowercase().contains("terminal"), "{text}");
        assert!(!planning::has_approval(&repo, &run).unwrap());
    }
}

#[test]
fn chat_bounds_and_flattens_quoted_typed_answers() {
    let (_, repo, run, packet) = setup_chat();
    let discovered = git::discover(&repo).unwrap();
    let input = &packet["approvalPrompt"]["args"];
    let long = "å".repeat(310);
    for (answer, expected) in [
        (
            "  Use\t`CSV`\r\n instead  ".to_string(),
            "Use CSV instead".to_string(),
        ),
        ("å".repeat(300), "å".repeat(300)),
        (long, format!("{}…", "å".repeat(299))),
    ] {
        provenance_next(&repo);
        let reply = forwarded_chat(&discovered, &chat_request("synthetic", input, &answer));
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.starts_with(&format!(
                "The owner wrote `{expected}` in the approval prompt"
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
        ("synthetic", "does not hold run"),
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
fn chat_approval_after_terminal_approval_finds_no_open_approval() {
    let (_, repo, run, reply) = setup_chat();
    let discovered = git::discover(&repo).unwrap();
    let commit = approve(&discovered, &run, &mut Yes).unwrap();
    let answer = forwarded_chat(
        &discovered,
        &chat_request("synthetic", &reply["approvalPrompt"]["args"], "Approve"),
    );
    assert!(
        answer["text"]
            .as_str()
            .unwrap()
            .contains("no open plan approval"),
        "{answer}"
    );
    assert_eq!(read_chain(&repo, &run).unwrap().pop().unwrap().0, commit);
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
fn chat_prompt_lists_each_covered_line_and_leaves_out_empty_sections() {
    let (_, repo, run, reply) = setup_chat();
    let text = reply["approvalPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    let covered = planning::covered_plan(&repo, &run).unwrap();
    assert!(covered.decisions.is_empty(), "the fixture has no decisions");
    assert_eq!(
        text,
        format!(
            "### Export rows\n\n#### Intent\nKeep exported rows readable.\n\n#### Done when\n1. Rows are exported.\n2. Empty input works.\n\n#### Behavior choices\n- Rows export as plain text.\n\n#### Out of scope\n- Remote storage.\n\n#### Tests\n- Failing test required: yes\n- Skip reason: none\n\n{}\n\nApprove this plan? {}.",
            adlc_ticket::approval::APPENDIX_NOTE,
            approve::link(
                "See the full spec",
                &git::discover(&repo)
                    .unwrap()
                    .top
                    .join(format!(".adlc/changes/{run}/spec.md"))
            )
        )
    );
    assert!(text.contains("[See the full spec]("), "{text}");
    assert!(text.contains(&format!("{run}/spec.md")), "{text}");
    assert!(
        !cfg!(windows) || !text.contains('\\'),
        "one separator: {text}"
    );
    let options = &reply["approvalPrompt"]["args"]["questions"][0]["options"];
    assert!(
        options[0]["description"]
            .as_str()
            .unwrap()
            .contains("git signing key"),
        "{options}"
    );
}

#[test]
fn chat_prompt_keeps_list_items_and_shows_decisions() {
    let covered = adlc_ticket::approval::Covered {
        existing_work: None,
        known_gaps: None,
        changed_tests: None,
        outside_states: None,
        intent: "".into(),
        done_when: "1. Rows are exported.\n   Even long ones.\n2. Empty input works.".into(),
        behavior_choices: "Rows keep their order.".into(),
        out_of_scope: "- Remote storage.".into(),
        decisions: vec![("D1".into(), "Use plain text".into())],
        tests: None,
        retractions: Vec::new(),
    };
    assert_eq!(
        approve::prompt_body(&covered),
        format!(
            "#### Done when\n1. Rows are exported.\n   Even long ones.\n2. Empty input works.\n\n#### Behavior choices\n- Rows keep their order.\n\n#### Out of scope\n- Remote storage.\n\n#### Decisions\n- Use plain text\n\n{}",
            adlc_ticket::approval::APPENDIX_NOTE
        )
    );
}

#[test]
fn chat_prompt_shows_the_tests_fields() {
    let covered = adlc_ticket::approval::Covered {
        existing_work: None,
        known_gaps: None,
        changed_tests: None,
        outside_states: None,
        intent: "Fix a label.".into(),
        done_when: "The label reads Save.".into(),
        behavior_choices: "".into(),
        out_of_scope: "".into(),
        decisions: vec![],
        tests: Some(adlc_ticket::approval::Tests {
            required: false,
            skip_reason: Some("Copy change only.".into()),
        }),
        retractions: Vec::new(),
    };
    assert_eq!(
        approve::prompt_body(&covered),
        format!(
            "#### Intent\nFix a label.\n\n#### Done when\n1. The label reads Save.\n\n#### Tests\n- Failing test required: no\n- Skip reason: Copy change only.\n\n{}",
            adlc_ticket::approval::APPENDIX_NOTE
        )
    );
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

#[test]
fn chat_prompt_joins_an_unmarked_wrapped_outcome() {
    let covered = adlc_ticket::approval::Covered {
        existing_work: None,
        intent: "".into(),
        done_when: "Rows are exported.\n   Even long ones.\nEmpty input works.".into(),
        behavior_choices: "Rows keep their order.".into(),
        out_of_scope: "Remote storage.".into(),
        known_gaps: None,
        changed_tests: None,
        outside_states: None,
        decisions: vec![],
        tests: None,
        retractions: Vec::new(),
    };
    assert_eq!(
        approve::prompt_body(&covered),
        format!(
            "#### Done when\n1. Rows are exported. Even long ones.\n2. Empty input works.\n\n#### Behavior choices\n- Rows keep their order.\n\n#### Out of scope\n- Remote storage.\n\n{}",
            adlc_ticket::approval::APPENDIX_NOTE
        )
    );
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
    // A published approval brings no notice about a failed push.
    let reply = ask(&engine, "next", json!({}));
    assert!(
        !reply["instruction"]
            .as_str()
            .unwrap_or_default()
            .contains("origin has not taken it yet"),
        "{reply}"
    );
    // The run moves on at done: nothing is left to publish.
    let done = ask(&engine, "done", json!({}));
    assert_eq!(done["ok"], true, "{done}");
    assert_ne!(done["step"], "plan-approval", "{done}");
}

#[test]
fn a_chat_approval_that_origin_refuses_says_it_is_signed_and_asks_for_done() {
    let (engine, repo, run, packet) = setup_chat();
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
    let answer = forwarded_chat(
        &git::discover(&repo).unwrap(),
        &chat_request("synthetic", &packet["approvalPrompt"]["args"], "Approve"),
    );
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("signed the owner's plan approval"), "{text}");
    assert!(text.contains("publishing it failed"), "{text}");
    assert!(text.contains("action done"), "{text}");
    assert!(!text.contains("did not sign"), "{text}");
    assert_eq!(read_chain(&repo, &run).unwrap().len(), 1);
    let reply = ask(&engine, "next", json!({}));
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .contains("origin has not taken it yet"),
        "{reply}"
    );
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
    std::fs::write(
        repo.join(format!(".adlc/changes/{run}/questions.json")),
        r#"[{"id":"D1","text":"Add a header row?","options":["Yes","No"],"recommended":"Yes","reason":"Names the columns."}]"#,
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
    std::fs::remove_file(repo.join(format!(".adlc/changes/{run}/questions.json"))).unwrap();
    assert_eq!(ask(&engine, "approve", request)["ok"], true);
    assert!(planning::has_approval(&repo, &run).unwrap());
}
