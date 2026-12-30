use crate::fixture;

use adlc::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use fixture::{Repo, git};
use serde_json::{Value, json};

fn engine(repo: &Repo) -> Engine {
    let steps = ["static-checks", "plan", "questions", "build", "finish"]
        .into_iter()
        .map(|id| Step {
            id,
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise publication without a provider or command runner.",
            check: |_| Outcome::Pass,
            dispatch: None,
        })
        .collect();
    Engine::new(repo.0.clone(), StepTable::new(steps).unwrap())
}

fn call(engine: &Engine, op: &str) -> Value {
    {
        engine.handle(&json!({
            "session": "publication-test", "op": op, "request": "Clarify documentation"
        }))
    }
}

fn setup() -> (Repo, Engine, String) {
    let repo = Repo::new();
    repo.bare();
    let engine = engine(&repo);
    let started = call(&engine, "start");
    assert_eq!(started["step"], "static-checks", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    adlc_evidence::put_evidence(
        &repo.0,
        &run,
        adlc_evidence::EvidenceKind::Lesson,
        b"Synthetic lesson\n",
    )
    .unwrap();
    // Establish a successful publication before testing offline planning.
    // Unpublished evidence is pending work, not an unchanged offline-safe step.
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "plan", "{reply}");
    (repo, engine, run)
}

fn missing_origin(repo: &Repo) {
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            repo.0.join(".git/missing.git").to_str().unwrap(),
        ],
    );
}

#[test]
fn unchecked_done_retries_a_previously_failed_not_run_publication() {
    let (repo, engine, run) = setup();
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &repo.0,
        ticket: &run,
        step: "review",
        reason: "No reviewer; configure one.",
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    let local = adlc_evidence::local_refs(&repo.0, &run).unwrap();
    missing_origin(&repo);
    assert!(adlc_evidence::publish(&repo.0, &run).is_err());
    let failed = call(&engine, "done");
    assert_eq!(failed["refusal"]["code"], "evidence", "{failed}");
    assert_eq!(call(&engine, "next")["step"], "plan");
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            repo.0.join(".git/remote.git").to_str().unwrap(),
        ],
    );
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "questions", "{reply}");
    assert_eq!(adlc_evidence::local_refs(&repo.0, &run).unwrap(), local);
    assert_eq!(
        adlc_evidence::local_refs(&repo.0.join(".git/remote.git"), &run).unwrap(),
        local
    );
}

#[test]
fn unchanged_plan_passes_with_unreachable_origin() {
    let (repo, engine, _) = setup();
    missing_origin(&repo);
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "questions", "{reply}");
}

#[cfg(unix)]
#[test]
fn unchecked_done_sends_the_host_window_before_a_slow_push() {
    let Some(marker) = slow_push_marker("unchecked_done_sends_the_host_window_before_a_slow_push")
    else {
        return;
    };
    let (repo, engine, run) = setup();
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &repo.0,
        ticket: &run,
        step: "review",
        reason: "No reviewer.",
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    let reply = serve_before_slow_push(&engine, marker, "done");
    assert_eq!(reply["step"], "questions");
    assert_eq!(
        adlc_evidence::local_refs(&repo.0, &run).unwrap(),
        adlc_evidence::local_refs(&repo.0.join(".git/remote.git"), &run).unwrap()
    );
}

fn signal_start_repo() -> Repo {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"worktree":{"mode":"off"}}"#,
    );
    repo
}

#[test]
fn start_allows_a_non_clashing_adlc_branch_and_renames_a_mirror_clash() {
    let repo = signal_start_repo();
    git(
        &repo.0,
        &["switch", "--quiet", "-c", "adlc/repository-checks"],
    );
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        git(&repo.0, &["branch", "--show-current"]).trim(),
        "adlc/repository-checks"
    );

    let repo = signal_start_repo();
    git(&repo.0, &["switch", "--quiet", "-c", "adlc/cert/x"]);
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        git(&repo.0, &["branch", "--show-current"]).trim(),
        "adlc-run/cert/x"
    );
    assert!(
        reply["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("renamed it to `adlc-run/cert/x`"),
        "{reply}"
    );
}

#[cfg(unix)]
fn slow_push_marker(test: &str) -> Option<std::path::PathBuf> {
    use std::{os::unix::fs::PermissionsExt, process::Command};
    const MARKER: &str = "ADLC_TEST_SLOW_PUSH_MARKER";
    if std::env::var_os(MARKER).is_none() {
        let fixture = Repo::empty();
        let paths = std::env::var_os("PATH").unwrap();
        let real_git = std::env::split_paths(&paths)
            .map(|p| p.join("git"))
            .find(|p| p.is_absolute() && p.is_file())
            .unwrap();
        let wrapper = fixture.0.join("git");
        let marker = fixture.0.join("push");
        let quote =
            |path: &std::path::Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nmarker={}\nreal={}\n{}",
                quote(&marker),
                quote(&real_git),
                r#"
for arg do
    if [ "$arg" = push ] && [ -f "$marker.on" ]; then
        : > "$marker"
        sleep 2
        break
    fi
done
exec "$real" "$@"
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("publication::{test}").as_str(),
                "--nocapture",
            ])
            .env(MARKER, marker)
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(fixture.0.clone()).chain(std::env::split_paths(&paths)),
                )
                .unwrap(),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return None;
    }
    std::env::var_os(MARKER).map(Into::into)
}

#[cfg(unix)]
fn serve_before_slow_push(engine: &Engine, marker: std::path::PathBuf, op: &str) -> Value {
    use std::{
        io::{self, Write},
        path::PathBuf,
    };
    #[derive(Default)]
    struct Wire {
        bytes: Vec<u8>,
        marker: PathBuf,
        push_started: Vec<bool>,
    }
    impl Write for Wire {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.bytes.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.push_started.push(self.marker.exists());
            Ok(())
        }
    }
    std::fs::write(marker.with_extension("on"), []).unwrap();
    let mut wire = Wire {
        marker,
        ..Wire::default()
    };
    let request = json!({"id":1,"session":"publication-test","op":op,"request":"Clarify documentation","replyBudget":true});
    { adlc::serve::serve(engine, format!("{request}\n").as_bytes(), &mut wire) }.unwrap();
    let replies: Vec<Value> = String::from_utf8(wire.bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        replies[0],
        json!({"id":1,"replyTimeoutMs":600000,"phase":"publication"}),
        "{replies:?}"
    );
    assert_eq!(
        wire.push_started,
        [false, true],
        "send the limit before git push"
    );
    replies[1].clone()
}

fn start_wire_with_origin(phased: bool) -> Vec<Value> {
    let repo = signal_start_repo();
    repo.bare();
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let mut request = json!({"id":1,"session":"publication-test","op":"start","request":"Clarify documentation","replyBudget":true});
    if phased {
        request["replyPhases"] = json!(true);
    }
    let mut out = Vec::new();
    { adlc::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut out) }.unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn phased_start_announces_git_before_publication() {
    let lines = start_wire_with_origin(true);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(
        lines[0],
        json!({"id":1,"replyTimeoutMs":20000,"stage":"git"})
    );
    assert_eq!(
        lines[1],
        json!({"id":1,"replyTimeoutMs":600000,"phase":"publication"})
    );
    assert_eq!(lines[2]["ok"], true, "{lines:?}");
}

#[test]
fn phased_start_requires_reply_budget_opt_in() {
    let repo = signal_start_repo();
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let request = json!({"id":1,"session":"publication-test","op":"start","request":"Clarify documentation","replyPhases":true});
    let mut out = Vec::new();
    { adlc::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut out) }.unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["ok"], true, "{lines:?}");
}

#[cfg(unix)]
#[test]
fn phased_named_issue_sends_issue_and_following_git_frames() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("ADLC_PHASED_ISSUE_CHILD").is_none() {
        let dir = adlc_conformance::fixture::Scratch::temp("adlc-gh-phase");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let gh = dir.join("gh");
        std::fs::write(&gh, "#!/bin/sh\nif [ \"$1\" != api ]; then exit 1; fi\ncase \"$2\" in\n*/comments*) printf '%s\\n' '[]' ;;\n*) printf '%s\\n' '{\"number\":123,\"title\":\"Synthetic\",\"html_url\":\"https://github.com/example/project/issues/123\",\"body\":\"A note\"}' ;;\nesac\n").unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(
            std::iter::once(dir.path.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "publication::phased_named_issue_sends_issue_and_following_git_frames",
                "--nocapture",
            ])
            .env("ADLC_PHASED_ISSUE_CHILD", "1")
            .env("PATH", path)
            .output()
            .unwrap();
        drop(dir);
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return;
    }
    let repo = signal_start_repo();
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let request = json!({"id":1,"session":"publication-test","op":"start","request":"Fix example/project#123","replyBudget":true,"replyPhases":true});
    let mut out = Vec::new();
    { adlc::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut out) }.unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        &lines[..3],
        &[
            json!({"id":1,"replyTimeoutMs":20000,"stage":"git"}),
            json!({"id":1,"replyTimeoutMs":25000,"stage":"issue"}),
            json!({"id":1,"replyTimeoutMs":20000,"stage":"git"})
        ],
        "{lines:?}"
    );
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(lines[3]["ok"], true, "{lines:?}");
    let issue = repo
        .0
        .join(".git/adlc-next/runs")
        .join(lines[3]["run"].as_str().unwrap())
        .join("issue.md");
    assert!(
        std::fs::read_to_string(issue)
            .unwrap()
            .contains("Synthetic")
    );
}

#[test]
fn build_done_keeps_its_check_budget_and_announces_publication_separately() {
    let (repo, engine, run) = setup();
    assert_eq!(call(&engine, "done")["step"], "questions");
    assert_eq!(call(&engine, "done")["step"], "build");
    adlc_evidence::put_evidence(
        &repo.0,
        &run,
        adlc_evidence::EvidenceKind::Lesson,
        b"Synthetic post-check evidence\n",
    )
    .unwrap();
    let mut out = Vec::new();
    adlc::serve::serve(
        &engine,
        &b"{\"id\":1,\"session\":\"publication-test\",\"op\":\"done\",\"replyBudget\":true}\n"[..],
        &mut out,
    )
    .unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines[0],
        json!({"id":1,"replyTimeoutMs":(adlc_packs::steps::STEP_BUDGET + std::time::Duration::from_secs(60)).as_millis()})
    );
    assert_eq!(
        lines[1],
        json!({"id":1,"replyTimeoutMs":600000,"phase":"publication"}),
        "{lines:?}"
    );
    assert_eq!(lines[2]["step"], "finish");
    assert_eq!(
        adlc_evidence::local_refs(&repo.0, &run).unwrap(),
        adlc_evidence::local_refs(&repo.0.join(".git/remote.git"), &run).unwrap()
    );
}

#[test]
fn done_progress_does_not_follow_publication_when_done_opens_premortem() {
    let repo = Repo::new();
    repo.bare();
    let steps = ["static-checks", "premortem", "after", "finish"]
        .into_iter()
        .map(|id| Step {
            id,
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise a done that publishes and recurses into the premortem step.",
            check: |_| Outcome::Pass,
            dispatch: None,
        })
        .collect();
    let engine = Engine::new(repo.0.clone(), StepTable::new(steps).unwrap());
    let started = call(&engine, "start");
    assert_eq!(started["step"], "static-checks", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    adlc_evidence::put_evidence(
        &repo.0,
        &run,
        adlc_evidence::EvidenceKind::Lesson,
        b"Synthetic pending prompt evidence\n",
    )
    .unwrap();
    let mut out = Vec::new();
    adlc::serve::serve(
        &engine,
        &b"{\"id\":1,\"session\":\"publication-test\",\"op\":\"done\",\"replyBudget\":true,\"replyProgress\":true}\n"[..],
        &mut out,
    )
    .unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines[0],
        json!({"id":1,"replyTimeoutMs":60000,"progress":true}),
        "{lines:?}"
    );
    assert_eq!(
        lines[1],
        json!({"id":1,"replyTimeoutMs":600000,"phase":"publication"}),
        "{lines:?}"
    );
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[2]["step"], "after", "{lines:?}");
}

#[test]
fn start_refuses_before_planning_when_origin_refuses_refs_adlc() {
    let repo = signal_start_repo();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    // Origin also refuses the branch mirror, so no namespace can hold the run.
    git(
        &remote,
        &["config", "--add", "receive.hideRefs", "refs/heads/adlc/"],
    );
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["refusal"]["code"], "publication-refused", "{reply}");
    assert_eq!(reply["refusal"]["audience"], "owner", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Origin refused a probe push to refs/adlc/probe/"),
        "{reply}"
    );
    assert!(message.contains("refs/adlc/*"), "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("accept pushes to refs/adlc/*"),
        "{reply}"
    );
    assert!(
        message.contains("Origin also refused the branch mirror probe refs/heads/adlc/probe/"),
        "{reply}"
    );
    assert!(reply.get("step").is_none(), "{reply}");
    assert_eq!(git(&repo.0, &["for-each-ref", "refs/adlc/"]), "");
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), "");
    assert_eq!(git(&remote, &["for-each-ref", "refs/heads/adlc/"]), "");

    git(&remote, &["config", "--unset-all", "receive.hideRefs"]);
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        !git(&remote, &["for-each-ref", "refs/adlc/"]).contains("refs/adlc/probe/"),
        "the probe leaves no ref on origin"
    );
}

/// Moves origin's `main` two commits ahead from `HEAD` of branch `try`, then
/// sets the local `origin/main` back to the old tip, as a clone that did not
/// fetch would have it. Returns the new remote tip.
fn stale_origin_main(repo: &Repo) -> String {
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    let old = git(&repo.0, &["rev-parse", "HEAD"]);
    git(&repo.0, &["switch", "--quiet", "-c", "try"]);
    repo.commit("merged-one.md", "One\n");
    let tip = repo.commit("merged-two.md", "Two\n");
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&repo.0, &["update-ref", "refs/remotes/origin/main", &old]);
    tip
}

#[test]
fn start_refuses_a_stale_origin_default_branch_that_head_already_holds() {
    let repo = signal_start_repo();
    let remote = repo.bare();
    let tip = stale_origin_main(&repo);
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["refusal"]["code"], "stale-base", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("refs/remotes/origin/main"), "{reply}");
    assert!(message.contains(&tip[..12]), "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .starts_with("Run `git fetch origin`, then call start again."),
        "{reply}"
    );
    assert!(reply.get("step").is_none(), "{reply}");
    assert_eq!(git(&repo.0, &["for-each-ref", "refs/adlc/"]), "");
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), "");

    git(&repo.0, &["fetch", "--quiet", "origin"]);
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap();
    let state = std::fs::read_to_string(
        repo.0
            .join(".git/adlc-next/runs")
            .join(run)
            .join("state.json"),
    )
    .unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["signal_base"]["base"], tip, "{state}");
}

#[test]
fn start_does_not_refuse_a_stale_base_when_origin_cannot_be_read() {
    let repo = signal_start_repo();
    repo.bare();
    stale_origin_main(&repo);
    let old = git(&repo.0, &["rev-parse", "refs/remotes/origin/main"]);
    missing_origin(&repo);
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    // Publication still reports the unreadable origin, as before the check.
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert_eq!(
        git(&repo.0, &["rev-parse", "refs/remotes/origin/main"]),
        old
    );
}

#[test]
fn start_publishes_to_the_branch_mirror_when_origin_refuses_only_refs_adlc() {
    let repo = signal_start_repo();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap().to_owned();
    let local = adlc_evidence::local_refs(&repo.0, &run).unwrap();
    assert!(!local.is_empty(), "start writes evidence refs");
    for (name, oid) in &local {
        assert_eq!(
            &git(&remote, &["rev-parse", &adlc_evidence::mirror_name(name)]),
            oid,
            "the run publishes {name} to its branch mirror"
        );
    }
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), "");
    assert!(
        !git(&remote, &["for-each-ref", "refs/heads/adlc/"]).contains("refs/heads/adlc/probe/"),
        "the probe leaves no branch on origin"
    );
    assert_eq!(git(&repo.0, &["for-each-ref", "refs/heads/adlc/"]), "");
    // The run keeps its namespace: a later publication goes to the mirror too.
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(state_file(&repo, &run)).unwrap()).unwrap();
    assert_eq!(state["publication"], "branches", "{state}");
}

fn state_file(repo: &Repo, run: &str) -> std::path::PathBuf {
    fn find(dir: &std::path::Path, run: &str) -> Option<std::path::PathBuf> {
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name == run)
                    && path.join("state.json").is_file()
                {
                    return Some(path.join("state.json"));
                }
                if let Some(found) = find(&path, run) {
                    return Some(found);
                }
            }
        }
        None
    }
    find(&repo.0.join(".git"), run).expect("the run has a state file")
}

#[test]
fn start_refuses_when_the_owner_turned_the_branch_mirror_off() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"worktree":{"mode":"off"},"publication":{"branchMirror":false}}"#,
    );
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["refusal"]["code"], "publication-refused", "{reply}");
    assert!(
        reply["refusal"]["next"].as_str().unwrap().contains(
            "Or allow the branch mirror refs/heads/adlc/*: remove publication.branchMirror from .adlc/config.json or set it to true."
        ),
        "{reply}"
    );
    assert_eq!(git(&remote, &["for-each-ref", "refs/heads/adlc/"]), "");
}

#[test]
fn start_refuses_a_publication_setting_it_does_not_know() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"worktree":{"mode":"off"},"publication":{"branchMirror":"no"}}"#,
    );
    repo.bare();
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["refusal"]["code"], "config", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("publication.branchMirror must be true or false."),
        "{reply}"
    );
}

/// A clone of `remote` fetched with `--depth 1`, as cloud sessions clone, on a
/// branch `work` with one commit on top of origin's `main`.
fn shallow_clone(remote: &std::path::Path) -> Repo {
    let clone = Repo::empty();
    let path = remote.to_str().unwrap().replace('\\', "/");
    // A file URL needs a third slash before a Windows drive letter.
    let url = if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    };
    git(&clone.0, &["remote", "add", "origin", &url]);
    git(&clone.0, &["fetch", "--quiet", "--depth", "1", "origin"]);
    git(
        &clone.0,
        &[
            "switch",
            "--quiet",
            "-c",
            "work",
            "refs/remotes/origin/main",
        ],
    );
    clone.commit("work.md", "Work\n");
    clone
}

#[test]
fn start_on_a_shallow_clone_refuses_with_the_fetch_and_then_starts() {
    let repo = signal_start_repo();
    let remote = repo.bare();
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    let clone = shallow_clone(&remote);
    // Origin's main moves on, and the clone fetches it shallow again. The
    // history that joins `work` to the new tip is now missing.
    repo.commit("merged.md", "Merged\n");
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(&clone.0, &["fetch", "--quiet", "--depth", "1", "origin"]);
    assert_eq!(
        git(&clone.0, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    let engine = Engine::new(clone.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["refusal"]["code"], "signals-diff", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("this clone is shallow"),
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"], "Run `git fetch --unshallow origin`, then call start again.",
        "{reply}"
    );
    assert!(reply.get("step").is_none(), "{reply}");
    // The refusal reads only local refs: it fetches and pushes nothing.
    assert_eq!(
        git(&clone.0, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    assert_eq!(git(&clone.0, &["for-each-ref", "refs/adlc/"]), "");
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), "");

    git(&clone.0, &["fetch", "--quiet", "--unshallow", "origin"]);
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
}

/// A real `git clone --depth 1 --branch feature` of a bare origin.
fn single_branch_clone() -> (Repo, Repo) {
    let source = signal_start_repo();
    let remote = source.bare();
    git(&source.0, &["push", "--quiet", "origin", "main"]);
    git(&source.0, &["checkout", "--quiet", "-b", "feature"]);
    source.commit("feature.txt", "synthetic feature\n");
    git(&source.0, &["push", "--quiet", "origin", "feature"]);
    let clone = Repo(source.0.join(".git/single-branch-clone"));
    git(
        &source.0,
        &[
            "clone",
            "--quiet",
            "--no-local",
            "--depth",
            "1",
            "--branch",
            "feature",
            remote.to_str().unwrap(),
            clone.0.to_str().unwrap(),
        ],
    );
    for (key, value) in [
        ("user.name", "Test Author"),
        ("user.email", "author@example.org"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone.0, &["config", key, value]);
    }
    (source, clone)
}

#[test]
fn start_refuses_a_base_that_is_the_run_branch_in_a_single_branch_shallow_clone() {
    let (_source, clone) = single_branch_clone();
    assert_eq!(
        git(&clone.0, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    // Some clone setups, for example a tool that runs `git remote set-head`, leave
    // `origin/HEAD` on the cloned branch. Plain git 2.43 sets no `origin/HEAD` here.
    git(&clone.0, &["remote", "set-head", "origin", "feature"]);
    assert_eq!(
        git(&clone.0, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/feature"
    );
    let engine = Engine::new(clone.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["refusal"]["code"], "base-is-run-branch", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.starts_with("Read origin's default branch with `git ls-remote --symref origin HEAD`."),
        "{reply}"
    );
    assert!(
        next.contains("`git remote set-branches --add origin <default>`"),
        "{reply}"
    );
    assert!(reply.get("step").is_none(), "{reply}");

    // The named next action fixes the clone.
    git(&clone.0, &["remote", "set-branches", "origin", "*"]);
    git(&clone.0, &["fetch", "--quiet", "--unshallow", "origin"]);
    git(&clone.0, &["remote", "set-head", "origin", "--auto"]);
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn start_keeps_a_shallow_clone_of_the_default_branch_that_is_the_run_branch() {
    let source = signal_start_repo();
    let remote = source.bare();
    git(&source.0, &["push", "--quiet", "origin", "main"]);
    let clone = Repo(source.0.join(".git/default-branch-clone"));
    git(
        &source.0,
        &[
            "clone",
            "--quiet",
            "--no-local",
            "--depth",
            "1",
            "--branch",
            "main",
            remote.to_str().unwrap(),
            clone.0.to_str().unwrap(),
        ],
    );
    git(&clone.0, &["remote", "set-head", "origin", "main"]);
    for (key, value) in [
        ("user.name", "Test Author"),
        ("user.email", "author@example.org"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone.0, &["config", key, value]);
    }
    assert!(
        !git(&clone.0, &["config", "--get-all", "remote.origin.fetch"]).contains('*'),
        "a depth-1 clone tracks one branch"
    );
    let engine = Engine::new(clone.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn start_names_a_kept_probe_branch_in_one_short_line_and_adds_no_second_one() {
    let repo = signal_start_repo();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    // Like a ruleset that blocks deletion: origin keeps the mirror probe branch.
    git(&remote, &["config", "receive.denyDeletes", "true"]);
    let engine = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let reply = call(&engine, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    let probes = git(
        &remote,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads/adlc/probe/",
        ],
    );
    assert_eq!(probes.lines().count(), 1, "{probes}");
    let branch = probes.trim().strip_prefix("refs/heads/").unwrap();
    let notice = reply["notice"].as_str().unwrap_or_default();
    let expected = format!(
        "Origin refused refs/adlc/*, so this run publishes its evidence to the branch mirror refs/heads/adlc/* on origin. Keep adlc/** out of push-triggered workflows. To refuse instead, set publication.branchMirror to false in .adlc/config.json. Origin kept the probe branch {branch}. It is harmless, and the next probe reuses it."
    );
    assert!(notice.contains(&expected), "{reply}");
    // A second run on the same origin reuses the kept branch.
    git(&repo.0, &["switch", "--quiet", "-c", "second"]);
    let second = Engine::new(repo.0.clone(), adlc::steps::signals_fixture());
    let again = {
        second.handle(&json!({"session": "second-run", "op": "start", "request": "Clarify more"}))
    };
    assert_eq!(again["ok"], true, "{again}");
    assert_eq!(
        git(
            &remote,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads/adlc/probe/"
            ]
        ),
        probes,
        "start adds no second probe branch"
    );
}

/// When the probe does not read origin, `start` fetches the default branch only from an origin
/// that it can reach without SSH. Each row: name, fetch URL, push URL.
///
/// A synthetic `ssh` program records each call, and `start` never runs it.
///
/// - With an SSH fetch URL and an unreadable push URL, `start` does not fetch, keeps the local
///   ref, and keeps the stale-base notice. The publication then reports the unreadable push URL.
/// - With a local fetch URL and an unreadable push URL, the fetch moves the local ref, and
///   `start` refuses the stale base.
/// - With an SSH push URL and a missing local fetch URL, the fetch fails, the local ref stays,
///   and `start` keeps the stale-base notice.
#[cfg(unix)]
#[test]
fn start_fetches_the_default_branch_when_the_probe_does_not_read_origin() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    for (name, case) in [
        ("SSH origin", "ssh-fetch"),
        ("local origin", "local-fetch"),
        ("fetch fails", "failed-fetch"),
    ] {
        let repo = signal_start_repo();
        let remote = repo.bare();
        let tip = stale_origin_main(&repo);
        let old = git(&repo.0, &["rev-parse", "refs/remotes/origin/main"]);
        let ssh = repo.0.join(".git/fake-ssh");
        let marker = repo.0.join(".git/fake-ssh-called");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 1\n",
                marker.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let missing = repo.0.join(".git/missing.git");
        let ssh_url = "ssh://git@example.invalid/project.git";
        let mut path_override = None;
        let mut probe_tools = None;
        match case {
            "ssh-fetch" => {
                git(
                    &repo.0,
                    &[
                        "remote",
                        "set-url",
                        "--push",
                        "origin",
                        missing.to_str().unwrap(),
                    ],
                );
                git(&repo.0, &["remote", "set-url", "origin", ssh_url]);
            }
            "local-fetch" => {
                git(
                    &repo.0,
                    &[
                        "remote",
                        "set-url",
                        "--push",
                        "origin",
                        missing.to_str().unwrap(),
                    ],
                );
            }
            _ => {
                // The push URL still works. A wrapper makes the probe's first `ls-remote`
                // fail, so the probe does not read origin. The fetch URL is local and missing,
                // so the fetch fails and keeps the notice; publication then succeeds.
                git(
                    &repo.0,
                    &[
                        "remote",
                        "set-url",
                        "--push",
                        "origin",
                        remote.to_str().unwrap(),
                    ],
                );
                git(
                    &repo.0,
                    &["remote", "set-url", "origin", missing.to_str().unwrap()],
                );
                let tools = adlc_conformance::fixture::Scratch::temp("fresh-base-git");
                let paths = std::env::var_os("PATH").unwrap();
                let real_git = std::env::split_paths(&paths)
                    .map(|p| p.join("git"))
                    .find(|p| p.is_absolute() && p.is_file())
                    .unwrap();
                let quote = |path: &std::path::Path| {
                    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
                };
                let failed = tools.path().join("probe-failed");
                let wrapper = tools.path().join("git");
                std::fs::write(
                    &wrapper,
                    format!(
                        "#!/bin/sh\nmarker={}\nreal={}\n{}",
                        quote(&failed),
                        quote(&real_git),
                        r#"for arg do
    case "$arg" in
        *refs/adlc/probe/*)
            if [ ! -f "$marker" ]; then
                : > "$marker"
                exit 1
            fi
            ;;
    esac
done
exec "$real" "$@"
"#
                    ),
                )
                .unwrap();
                std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
                path_override = Some(
                    std::env::join_paths(
                        std::iter::once(tools.path.clone()).chain(std::env::split_paths(&paths)),
                    )
                    .unwrap(),
                );
                // Keep the scratch folder alive until the end of this row.
                probe_tools = Some(tools);
            }
        }
        let mut command = crate::support::command();
        command
            .arg("serve")
            .current_dir(&repo.0)
            .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
            .env("GIT_SSH_COMMAND", &ssh)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        if let Some(path) = &path_override {
            command.env("PATH", path);
        }
        let mut child = command.spawn().unwrap();
        let request =
            json!({"session":"fresh-base","op":"start","request":"Clarify documentation"});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{request}\n").as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let line = String::from_utf8(out.stdout).unwrap();
        let reply: Value = serde_json::from_str(line.lines().next().unwrap_or_default())
            .unwrap_or_else(|error| panic!("{name}: {error}: {line}"));
        let tracking = git(&repo.0, &["rev-parse", "refs/remotes/origin/main"]);
        assert!(
            !marker.exists(),
            "{name}: start must not run the SSH command: {:?} {reply}",
            std::fs::read_to_string(&marker)
        );
        match case {
            "local-fetch" => {
                // The fetch moved the local ref, and the check still saw the stale base.
                assert_eq!(reply["refusal"]["code"], "stale-base", "{name}: {reply}");
                assert_eq!(tracking, tip, "{name}");
            }
            "failed-fetch" => {
                assert_eq!(reply["ok"], true, "{name}: {reply}");
                assert!(
                    reply["notice"]
                        .as_str()
                        .is_some_and(|notice| notice.contains("Start did not read origin")),
                    "{name}: {reply}"
                );
                assert_eq!(tracking, old, "{name}");
                assert!(
                    probe_tools
                        .as_ref()
                        .is_some_and(|tools| tools.path().join("probe-failed").exists()),
                    "{name}: the probe did not fail"
                );
            }
            _ => {
                // No fetch: the local ref stays, so the check cannot see the stale base. The
                // publication then reports the unreadable push URL, as before.
                assert_ne!(reply["refusal"]["code"], "stale-base", "{name}: {reply}");
                assert_eq!(tracking, old, "{name}");
            }
        }
    }
}
