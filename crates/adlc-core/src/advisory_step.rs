//! Workflow wiring for `advisory-check`. The `advisories` module owns the check.
use crate::advisories::{self, Verdict, osv::Client};
use crate::refusal::Refusal;
use crate::state::{Answer, AnswerBy, Question};
use crate::steps::{CheckCtx, Outcome, Step};

/// The run-folder file with the last verdict.
pub const RECORD_FILE: &str = "advisories.json";

/// The reply time that `done` reserves for the database requests.
pub const BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

pub fn step() -> Step {
    Step {
        id: "advisory-check",
        instruction: "Call done. The core asks a public advisory database about the dependency versions that the change adds. It sends only package names and versions. Do not change files in this step. If done asks about a critical or high advisory, relay the question to the owner unchanged. Do not answer it yourself.",
        may_write: &[],
        why: "A dependency version that the change adds can have a known critical or high advisory.",
        check,
        dispatch: None,
    }
}

/// The database client. Test builds never reach the public network: they use
/// `ADLC_OSV_URL`, a loopback stand-in, or a closed loopback port.
fn client() -> Client {
    #[cfg(feature = "fixture-tables")]
    {
        let mut client = Client::public();
        client.api = std::env::var("ADLC_OSV_URL").unwrap_or_else(|_| "http://127.0.0.1:9".into());
        client
    }
    #[cfg(not(feature = "fixture-tables"))]
    {
        Client::public()
    }
}

fn check(ctx: &CheckCtx) -> Outcome {
    if !ctx.on_done {
        return Outcome::Continue;
    }
    match run(ctx, &client()) {
        Ok(outcome) => outcome,
        Err(refusal) => Outcome::NotReady {
            message: refusal.message,
            next: refusal.next,
        },
    }
}

/// Runs the check with `client`. A blocking advisory that the owner did not
/// accept gives an owner question.
pub(crate) fn run(ctx: &CheckCtx, client: &Client) -> Result<Outcome, Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let base = crate::signals::recorded_run_base(ctx.top, ctx.state_dir, st.signal_base.as_ref())?;
    let base_config = crate::signals::base_config(ctx.top, base.as_deref())?;
    // The accept list comes from HEAD, as the lockfile diff does, so an
    // uncommitted edit cannot accept an advisory.
    let head_config = crate::signals::commit_config(ctx.top, "HEAD", "HEAD commit")?;
    let config = advisories::effective(
        &advisories::parse_config(base_config.as_deref())?,
        &advisories::parse_config(head_config.as_deref())?,
    );
    let verdict = if config.enabled == Some(false) {
        advisories::evaluate(vec![], &config, client)
    } else {
        let base = match base {
            Some(base) => base,
            None => adlc_packs::changes::empty_tree(ctx.top)
                .map_err(|e| Refusal::new("advisory-check", e.message, e.next))?,
        };
        let added = advisories::added_packages(ctx.top, &base, "HEAD")?;
        advisories::evaluate(added, &config, client)
    };
    let mut verdict = verdict;
    verdict.accept_by_owner(|advisory| owner_reason(ctx.answers, &advisory.id));
    let record = verdict.record();
    std::fs::write(ctx.state_dir.join(RECORD_FILE), format!("{record:#}\n")).map_err(|error| {
        Refusal::new(
            "advisory-check",
            format!("Cannot write {RECORD_FILE} in the run folder: {error}."),
            "Make the run folder writable, then call done.",
        )
    })?;
    let _ = crate::state::append_log(
        ctx.state_dir,
        &serde_json::json!({"event":"advisory-check","result":record["result"],"blocking":record["blocking"],"advice":record["advice"],"accepted":record["accepted"],"reason":record["reason"]}),
    );
    match verdict {
        Verdict::NotRun { reason } => {
            let repo = crate::git::discover(ctx.top)?;
            let signals = crate::signals::load(ctx.state_dir)?
                .map(|s| s.signals.ids())
                .unwrap_or_default();
            adlc_evidence::not_run(&adlc_evidence::NotRun {
                repo: &repo.top,
                ticket: ctx.run,
                step: "advisory-check",
                reason: &reason,
                signals: &signals,
                signer: &crate::signing::for_run(&repo, &st, ctx.eval)?.signer,
            })
            .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
            // A network problem or a repository that turned the check off never blocks the run.
            Ok(Outcome::Pass)
        }
        Verdict::Ran { blocking, .. } if blocking.is_empty() => Ok(Outcome::Pass),
        Verdict::Ran { blocking, .. } => Ok(Outcome::Ask {
            questions: blocking
                .iter()
                .map(|advisory| Question {
                    id: format!("{QUESTION_PREFIX}{}", advisory.id),
                    text: format!(
                        "The change adds a dependency version with a known advisory: {}. Accept it, or stop the run? To accept, answer `accept` and put the owner's reason in reply. To avoid it, stop and start a new run that moves the package to a version without the advisory.",
                        advisories::describe(advisory)
                    ),
                    options: vec!["accept".into(), "stop".into()],
                    recommended: None,
                    reason: None,
                })
                .collect(),
        }),
    }
}

/// The prefix of the owner question for one blocking advisory.
pub const QUESTION_PREFIX: &str = "advisory-";

/// The owner's reason for accepting `id`, when the owner answered `accept` with one.
fn owner_reason(answers: &[Answer], id: &str) -> Option<String> {
    let question = format!("{QUESTION_PREFIX}{id}");
    answers
        .iter()
        .rev()
        .find(|answer| answer.question == question)
        .filter(|answer| answer.by == AnswerBy::Owner && answer.text.trim() == "accept")
        .and_then(|answer| answer.reply.as_deref())
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(String::from)
}

/// An `accept` answer needs the owner's reason in reply.
pub(crate) fn check_answer(question: &str, text: &str, reply: Option<&str>) -> Result<(), Refusal> {
    if question.starts_with(QUESTION_PREFIX)
        && text.trim() == "accept"
        && reply.is_none_or(|reply| reply.trim().is_empty() || reply.trim() == "accept")
    {
        return Err(Refusal::new(
            "not-an-answer",
            format!("Accepting {question} needs the owner's reason."),
            "Ask the owner why the advisory is safe here. Answer `accept` with their words verbatim in reply. The question stays open.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::temp_repo;
    use serde_json::json;
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

    fn commit(dir: &std::path::Path, text: &str) {
        std::fs::write(dir.join("yarn.lock"), text).unwrap();
        git(dir, &["add", "--", "yarn.lock"]);
        git(dir, &["commit", "--quiet", "-m", "Synthetic lockfile"]);
    }

    fn closed_port() -> Client {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Client {
            api: format!("http://127.0.0.1:{port}"),
            curl: "curl".into(),
        }
    }

    /// A started run whose branch then adds `a@1.0.1` to yarn.lock.
    fn started(label: &str) -> (crate::testutil::Scratch, String, std::path::PathBuf) {
        let repo = temp_repo(label);
        // The fixture records statements without a signing key.
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"}}"#,
        )
        .unwrap();
        git(&repo, &["add", "--", ".adlc/config.json"]);
        commit(&repo, "a@^1:\n  version \"1.0.0\"\n");
        let engine = crate::engine::Engine::new(repo.to_path_buf(), crate::steps::stubs());
        let reply = crate::testutil::serve_once(
            &engine,
            &json!({"session":"advisories","op":"start","request":"Synthetic dependency bump"}),
        );
        let run = reply["run"].as_str().expect("a started run").to_string();
        commit(&repo, "a@^1:\n  version \"1.0.1\"\n");
        let common = crate::git::discover(&repo).unwrap().common_dir;
        let dir = crate::state::run_dir(&common, &run);
        (repo, run, dir)
    }

    #[test]
    fn offline_records_a_not_run_statement_and_passes() {
        let (repo, run, dir) = started("advisory-step-offline");
        let ctx = CheckCtx {
            eval: None,
            top: &repo,
            run: &run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        assert_eq!(run_check(&ctx, &closed_port()), Ok(Outcome::Pass));
        let chain = adlc_evidence::read_chain(&repo, &run).unwrap();
        let statements: Vec<adlc_evidence::Statement> = chain
            .iter()
            .map(|(_, bytes)| serde_json::from_slice(bytes).unwrap())
            .collect();
        let last = statements.last().expect("a not-run statement");
        assert_eq!(last.predicate.step, "advisory-check");
        let adlc_evidence::StepResult::NotRun { reason } = &last.predicate.result else {
            panic!("{:?}", last.predicate.result);
        };
        assert!(reason.contains("could not be reached"), "{reason}");
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(record["result"], "not-run");
    }

    fn answer(text: &str, reply: Option<&str>, by: AnswerBy) -> Answer {
        Answer {
            question: "advisory-SYNTH-CRIT".into(),
            text: text.into(),
            reply: reply.map(String::from),
            by,
            at: 0,
        }
    }

    #[test]
    fn a_new_critical_advisory_asks_the_owner_until_they_accept_with_a_reason() {
        let (repo, run, dir) = started("advisory-step-ask");
        let stub = crate::advisories::tests::Stub::start(vec![(
            "a@1.0.1",
            crate::advisories::tests::advisory("SYNTH-CRIT", "CRITICAL"),
        )]);
        let check = |answers: &[Answer]| {
            let ctx = CheckCtx {
                eval: None,
                top: &repo,
                run: &run,
                state_dir: &dir,
                answers,
                on_done: true,
            };
            super::run(&ctx, &stub.client()).unwrap()
        };
        for answers in [
            vec![],
            // An away policy cannot accept, and an accept needs a reason.
            vec![answer("accept", Some("Synthetic reason"), AnswerBy::Away)],
            vec![answer("accept", None, AnswerBy::Owner)],
        ] {
            let Outcome::Ask { questions } = check(&answers) else {
                panic!("a blocking advisory must ask the owner");
            };
            assert_eq!(questions.len(), 1);
            assert_eq!(questions[0].id, "advisory-SYNTH-CRIT");
            assert_eq!(questions[0].options, ["accept", "stop"]);
            assert!(
                questions[0]
                    .text
                    .contains("a@1.0.1 has critical advisory SYNTH-CRIT"),
                "{}",
                questions[0].text
            );
        }
        // Asking writes no statement.
        assert!(adlc_evidence::read_chain(&repo, &run).unwrap().is_empty());

        let accepted = [answer(
            "accept",
            Some("Synthetic: the affected function is never called."),
            AnswerBy::Owner,
        )];
        assert_eq!(check(&accepted), Outcome::Pass);
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(record["result"], "pass");
        assert_eq!(record["accepted"][0]["id"], "SYNTH-CRIT");
        assert_eq!(record["accepted"][0]["by"], "owner");
        assert_eq!(
            record["accepted"][0]["reason"],
            "Synthetic: the affected function is never called."
        );
    }

    #[test]
    fn the_accept_list_comes_from_head_not_the_working_tree() {
        let (repo, run, dir) = started("advisory-step-head-accept");
        let stub = crate::advisories::tests::Stub::start(vec![(
            "a@1.0.1",
            crate::advisories::tests::advisory("SYNTH-CRIT", "CRITICAL"),
        )]);
        let check = || {
            let ctx = CheckCtx {
                eval: None,
                top: &repo,
                run: &run,
                state_dir: &dir,
                answers: &[],
                on_done: true,
            };
            super::run(&ctx, &stub.client()).unwrap()
        };
        let accepting = r#"{"signing":{"mode":"unsigned"},"advisories":{"accept":[{"id":"SYNTH-CRIT","reason":"Synthetic: the affected function is never called."}]}}"#;
        // An uncommitted accept entry does not count.
        std::fs::write(repo.join(".adlc/config.json"), accepting).unwrap();
        assert!(
            matches!(check(), Outcome::Ask { .. }),
            "an uncommitted accept entry must not accept the advisory"
        );
        // The same entry committed at HEAD accepts it.
        git(&repo, &["add", "--", ".adlc/config.json"]);
        git(&repo, &["commit", "--quiet", "-m", "Synthetic accept"]);
        assert_eq!(check(), Outcome::Pass);
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(record["accepted"][0]["id"], "SYNTH-CRIT");
        assert_eq!(record["accepted"][0]["by"], "config");
    }

    #[test]
    fn an_accept_answer_needs_the_owners_reason() {
        for reply in [None, Some("  "), Some("accept")] {
            let refusal = check_answer("advisory-SYNTH-1", "accept", reply).unwrap_err();
            assert_eq!(refusal.code, "not-an-answer");
        }
        assert!(check_answer("advisory-SYNTH-1", "accept", Some("Synthetic reason")).is_ok());
        assert!(check_answer("advisory-SYNTH-1", "stop", None).is_ok());
        assert!(check_answer("not-run-build", "accept", None).is_ok());
    }

    #[test]
    fn checks_wait_for_done() {
        let (repo, run, dir) = started("advisory-step-probe");
        let ctx = CheckCtx {
            eval: None,
            top: &repo,
            run: &run,
            state_dir: &dir,
            answers: &[],
            on_done: false,
        };
        assert_eq!(check(&ctx), Outcome::Continue);
        assert!(!dir.join(RECORD_FILE).exists());
    }

    fn run_check(ctx: &CheckCtx, client: &Client) -> Result<Outcome, String> {
        run(ctx, client).map_err(|refusal| format!("{}: {}", refusal.code, refusal.message))
    }
}
