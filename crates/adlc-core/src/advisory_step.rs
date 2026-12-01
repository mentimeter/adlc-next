//! Workflow wiring for `advisory-check`. The `advisories` module owns the check.
use crate::advisories::{self, Verdict, osv::Client};
use crate::refusal::Refusal;
use crate::steps::{CheckCtx, Outcome, Step};

/// The run-folder file with the last verdict.
pub const RECORD_FILE: &str = "advisories.json";

/// The reply time that `done` reserves for the database requests.
pub const BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

pub fn step() -> Step {
    Step {
        id: "advisory-check",
        instruction: "Call done. The core asks a public advisory database about the dependency versions that the change adds. It sends only package names and versions. Do not change files in this step. If done refuses with critical or high advisories, relay the refusal to the owner unchanged and stop.",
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
        Err(refusal) if refusal.code == "advisory" => Outcome::Refused(refusal),
        Err(refusal) => Outcome::NotReady {
            message: refusal.message,
            next: refusal.next,
        },
    }
}

/// Runs the check with `client`. A blocking advisory gives an `advisory` refusal.
pub(crate) fn run(ctx: &CheckCtx, client: &Client) -> Result<Outcome, Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let base = crate::signals::recorded_run_base(ctx.top, ctx.state_dir, st.signal_base.as_ref())?;
    let base_config = crate::signals::base_config(ctx.top, base.as_deref())?;
    let working_config = match std::fs::read(ctx.top.join(".adlc/config.json")) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(Refusal::new(
                "config",
                format!("Cannot read .adlc/config.json: {error}."),
                "Make .adlc/config.json readable, then call done.",
            ));
        }
    };
    let config = advisories::effective(
        &advisories::parse_config(base_config.as_deref())?,
        &advisories::parse_config(working_config.as_deref())?,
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
        Verdict::Ran { blocking, .. } => Err(Refusal::new(
            "advisory",
            advisories::blocking_message(&blocking),
            "Ask the owner how to go on. Either stop this run and start a new one that moves each package to a version without the advisory, or have a person accept each advisory: add {\"id\":\"<advisory id>\",\"reason\":\"<why it is safe>\"} to `advisories.accept` in .adlc/config.json in a new run.",
        )),
    }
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

    #[test]
    fn a_new_critical_advisory_refuses_with_the_next_action() {
        let (repo, run, dir) = started("advisory-step-refuse");
        let stub = crate::advisories::tests::Stub::start(vec![(
            "a@1.0.1",
            crate::advisories::tests::advisory("SYNTH-CRIT", "CRITICAL"),
        )]);
        let ctx = CheckCtx {
            eval: None,
            top: &repo,
            run: &run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        let refusal = super::run(&ctx, &stub.client()).unwrap_err();
        assert_eq!(refusal.code, "advisory");
        assert!(
            refusal
                .message
                .contains("a@1.0.1 has critical advisory SYNTH-CRIT")
        );
        assert!(refusal.next.contains("advisories.accept"));
        // A refusal writes no statement.
        assert!(adlc_evidence::read_chain(&repo, &run).unwrap().is_empty());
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
