//! The owner resumes a stopped run at its stopped step, and ADLC refuses a resumption that
//! no longer matches the stop (contract §7.1, "Resume a stopped run: `adlc-next resume`").
use crate::support;

use adlc::{
    engine::Engine,
    git, resume, run_record,
    state::{self, Question, RunStatus, WaitingFor},
    steps::{self, CheckCtx, Outcome, Step, StepTable},
    stop,
};
use serde_json::{Value, json};
use std::path::Path;

struct Typed(bool);
impl resume::Confirm for Typed {
    fn confirm(&mut self, text: &str) -> bool {
        for label in [
            "Run:",
            "Branch:",
            "Request:",
            "Stopped at step:",
            "Stop reason:",
        ] {
            assert!(text.contains(label), "{text}");
        }
        self.0
    }
}

struct StopYes;
impl stop::Confirm for StopYes {
    fn confirm(&mut self, _: &str) -> bool {
        true
    }
}

/// Passes when the run folder holds a non-empty `review.md`.
fn review_check(ctx: &CheckCtx) -> Outcome {
    let relative = format!(".adlc/changes/{}/review.md", ctx.folder);
    match std::fs::read_to_string(ctx.top.join(&relative)) {
        Ok(text) if !text.trim().is_empty() => Outcome::Pass,
        _ => Outcome::NotReady {
            message: format!("`{relative}` is missing."),
            next: format!("Write a short note in `{relative}`, then call done."),
        },
    }
}

/// A one-step table whose step is `review`.
fn table() -> StepTable {
    StepTable::new(vec![Step {
        id: "review",
        instruction: "Write a short note in `.adlc/changes/{folder}/review.md`, then call `done`.",
        may_write: &[".adlc/changes/{folder}/review.md"],
        why: "A synthetic review step.",
        check: review_check,
        dispatch: None,
    }])
    .unwrap()
}

fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
    let mut request = json!({"session":"holder", "op":op});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    support::handle(engine, &request)
}

/// A run at `review` that waits for the owner's answer to its handover, on a branch that
/// holds its run folder when `folder` is true.
fn at_review_handover(
    label: &str,
    folder: bool,
) -> (adlc_conformance::fixture::Scratch, Engine, String) {
    let path = support::scratch_repo(label);
    let engine = Engine::new(path.to_path_buf(), table());
    let reply = ask(&engine, "start", json!({"request":"Add a synthetic note"}));
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap().to_owned();
    if folder {
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        std::fs::create_dir_all(path.join(format!(".adlc/changes/{run_folder}"))).unwrap();
        std::fs::write(
            path.join(format!(".adlc/changes/{run_folder}/spec.md")),
            "# Spec\n",
        )
        .unwrap();
        support::git(&path, &["add", "-A"]);
        support::git(&path, &["commit", "-q", "-m", "chore(plan): plan"]);
    }
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.waiting_for = WaitingFor::Owner;
    st.flail.insert("review".into(), 3);
    st.questions.push(Question {
        id: "handover-review".into(),
        text: "Retry?".into(),
        options: vec!["retry".into(), "stop".into()],
        ..Default::default()
    });
    state::save_atomic(&dir, &st).unwrap();
    (path, engine, run)
}

fn stop_run(path: &Path) {
    let repo = git::discover(path).unwrap();
    let reply = stop::stop(&repo, None, &mut StopYes).unwrap();
    assert_eq!(reply["status"], "stopped", "{reply}");
}

#[test]
fn a_stopped_review_resumes_at_review_records_both_and_runs_its_check_again() {
    let (path, engine, run) = at_review_handover("resume-at-review", true);
    stop_run(&path);
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let stopped = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(
        stopped.stopped_head.as_deref(),
        Some(support::git(&path, &["rev-parse", "HEAD"]).as_str()),
        "the stop saves the branch tip, with its record on the record ref"
    );
    // A late retry, a done and next each name the resumption.
    let resume_route = format!("adlc-next resume --run {run}");
    for reply in [
        ask(
            &engine,
            "answer",
            json!({"run":run,"question":"handover-review","text":"retry"}),
        ),
        ask(&engine, "done", json!({"run":run,"step":"review"})),
    ] {
        assert_eq!(reply["refusal"]["code"], "run-stopped", "{reply}");
        assert!(
            reply["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains(&resume_route),
            "{reply}"
        );
    }
    let next = ask(&engine, "next", json!({"run":run}));
    let instruction = next["instruction"].as_str().unwrap_or_default();
    assert!(instruction.contains(&resume_route), "{next}");
    assert!(instruction.contains("offer the resume page"), "{next}");
    assert!(instruction.contains("only when the owner asks"), "{next}");
    std::fs::write(dir.join(adlc_review::stopped::FILE), "{}").unwrap();

    let reply = resume::resume(&repo, &table(), None, &mut Typed(true)).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["status"], "open");
    assert_eq!(reply["step"], "review");
    assert_eq!(reply["waitingFor"], "agent");
    assert!(reply.get("notice").is_none(), "{reply}");

    let st = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(st.status, RunStatus::Open);
    assert_eq!(st.waiting_for, WaitingFor::Agent);
    assert!(st.questions.is_empty());
    assert!(
        !st.flail.contains_key("review"),
        "the resumption is a retry"
    );
    assert_eq!(
        (&st.stopped, st.stopped_at, &st.stopped_head),
        (&None, None, &None)
    );
    assert_eq!(st.resumes.len(), 1);
    assert_eq!(st.resumes[0].step.as_deref(), Some("review"));
    assert_eq!(st.resumes[0].stopped["by"], "owner");
    assert_eq!(st.resumes[0].stopped_at, stopped.stopped_at);
    assert!(!dir.join(adlc_review::stopped::FILE).exists());
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(
        last["request"],
        json!({"op":"resume","session":"cli","run":run,"source":"terminal"})
    );
    let record = run_record::build(&st);
    let kinds: Vec<&str> = record["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["stop", "resume"], "{record}");

    // The step carries no result over: its own check runs again and decides.
    let refused = ask(&engine, "done", json!({"run":run,"step":"review"}));
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("review.md"),
        "{refused}"
    );
}

/// What a case changes after the stop, and the reply it expects.
struct Case {
    name: &'static str,
    folder: bool,
    stop: bool,
    after: fn(&Path, &str),
    table: fn() -> StepTable,
    typed: bool,
    by_id: bool,
    code: &'static str,
}

fn nothing(_: &Path, _: &str) {}

fn edit_state(path: &Path, run: &str, edit: fn(&mut state::RunState)) {
    let repo = git::discover(path).unwrap();
    let mut st = state::load(&repo.common_dir, run).unwrap();
    edit(&mut st);
    state::save_atomic(&state::run_dir(&repo.common_dir, run), &st).unwrap();
}

/// Asks for `confirm` kind `resume` in the top-level chat `holder` and answers its page: the
/// yes choice when `yes`, else the no choice. The reply of the request when it refuses, else
/// the reply of the click. The click checks the run against this process's step table.
fn chat_resume(repo: &git::Repo, engine: &Engine, run: &str, yes: bool) -> Value {
    state::record_root(&repo.common_dir, "holder").unwrap();
    let prompt = support::serve(
        engine,
        &json!({"id":"r","session":"holder","op":"confirm","kind":"resume","params":{"run":run},"reason":"Continue the work"}),
    );
    if prompt["ok"] != true {
        return prompt;
    }
    let button = if yes {
        "Yes, resume the stopped run"
    } else {
        "Keep the run stopped"
    };
    adlc::approve::chat(
        repo,
        &json!({"session":"holder","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
    )
}

#[test]
fn a_resumption_refuses_what_no_longer_matches_the_stop() {
    let cases = [
        Case {
            name: "an open run",
            folder: false,
            stop: false,
            after: nothing,
            table,
            typed: true,
            by_id: false,
            code: "run-open",
        },
        Case {
            name: "a finished run",
            folder: false,
            stop: true,
            after: |path, run| edit_state(path, run, |st| st.status = RunStatus::Finished),
            table,
            typed: true,
            by_id: true,
            code: "run-finished",
        },
        Case {
            name: "an eval run",
            folder: false,
            stop: true,
            after: |path, run| edit_state(path, run, |st| st.eval = true),
            table,
            typed: true,
            by_id: true,
            code: "resume-eval",
        },
        Case {
            name: "the owner did not type resume",
            folder: true,
            stop: true,
            after: nothing,
            table,
            typed: false,
            by_id: false,
            code: "resume-cancelled",
        },
        Case {
            name: "a commit after the stop",
            folder: true,
            stop: true,
            after: |path, _| {
                std::fs::write(path.join("later.txt"), "later\n").unwrap();
                support::git(path, &["add", "later.txt"]);
                support::git(path, &["commit", "-q", "-m", "Later work"]);
            },
            table,
            typed: true,
            by_id: false,
            code: "resume-branch-moved",
        },
        Case {
            name: "a checkout on another branch",
            folder: true,
            stop: true,
            after: |path, _| {
                support::git(path, &["switch", "-q", "-c", "elsewhere"]);
            },
            table,
            typed: true,
            by_id: true,
            code: "resume-branch",
        },
        Case {
            name: "another open run on the branch",
            folder: false,
            stop: true,
            after: |path, _| {
                let engine = Engine::new(path.to_path_buf(), table());
                let started = ask(&engine, "start", json!({"request":"Begin again"}));
                assert_eq!(started["ok"], true, "{started}");
            },
            table,
            typed: true,
            by_id: true,
            code: "resume-other-run",
        },
        Case {
            name: "a core update that changed the step table",
            folder: true,
            stop: true,
            after: nothing,
            table: steps::stubs,
            typed: true,
            by_id: false,
            code: "table-mismatch",
        },
        Case {
            name: "a run that ADLC ended at a failure it could not fix",
            folder: true,
            stop: true,
            after: |path, run| {
                edit_state(path, run, |st| {
                    st.stopped = Some(
                        json!({"by":"core","moment":"review","policy":"unresolved","question":null,"reason":"The agent could not fix a failure at step `review` after the automatic retry.","report":"The run ended at step `review`."}),
                    );
                })
            },
            table,
            typed: true,
            by_id: true,
            code: "ok",
        },
        Case {
            name: "a stop from a core that saved no branch tip",
            folder: true,
            stop: true,
            after: |path, run| edit_state(path, run, |st| st.stopped_head = None),
            table,
            typed: true,
            by_id: false,
            code: "ok",
        },
    ];
    for case in cases {
        let label = format!("resume-{}", case.name.replace(' ', "-"));
        let (path, engine, run) = at_review_handover(&label, case.folder);
        if case.stop {
            stop_run(&path);
        }
        (case.after)(&path, &run);
        let repo = git::discover(&path).unwrap();
        let before = state::load(&repo.common_dir, &run).unwrap();
        let reply = resume::resume(
            &repo,
            &(case.table)(),
            case.by_id.then_some(run.as_str()),
            &mut Typed(case.typed),
        )
        .unwrap_or_else(|refusal| refusal.to_json());
        let saved = state::load(&repo.common_dir, &run).unwrap();
        if case.code != "ok" {
            // The page route refuses with the same code; its cancel is the owner's choice.
            let chat = chat_resume(&repo, &engine, &run, case.typed);
            assert_eq!(
                chat["refusal"]["code"], case.code,
                "{} (page): {chat}",
                case.name
            );
            assert_eq!(
                state::load(&repo.common_dir, &run).unwrap(),
                before,
                "{} (page): a refusal changes nothing",
                case.name
            );
        }
        if case.code == "ok" {
            assert_eq!(reply["ok"], true, "{}: {reply}", case.name);
            // Only a stop without a saved branch tip has the notice.
            assert_eq!(
                reply["notice"]
                    .as_str()
                    .is_some_and(|notice| notice.contains("cannot tell")),
                before.stopped_head.is_none(),
                "{}: {reply}",
                case.name
            );
            assert_eq!(saved.status, RunStatus::Open, "{}", case.name);
            continue;
        }
        assert_eq!(
            reply["refusal"]["code"], case.code,
            "{}: {reply}",
            case.name
        );
        assert_eq!(saved, before, "{}: a refusal changes nothing", case.name);
    }
}
