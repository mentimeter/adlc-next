//! Prove committed tests need the change and requested extra work needs code.
use crate::{
    PackError,
    command::{self, Exit},
    config,
    freeze::{self, Record},
    manifest,
    steps::{self, Ctx},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod tree;

#[derive(Clone, Copy, Debug)]
pub struct RunResult {
    pub exit: Exit,
    pub reported_test_failure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Proof(&'static str),
    Refuse(&'static str),
}
impl Decision {
    pub fn to_json(self) -> Value {
        match self {
            Self::Proof(kind) => json!({"result":"proof", "kind":kind}),
            Self::Refuse(result) => json!({"result":result}),
        }
    }
    fn accepted(self) -> Result<&'static str, PackError> {
        match self {
            Self::Proof(kind) => Ok(kind),
            Self::Refuse("base-proof-no-tests") => Err(PackError::new(
                "No test file changed since the base commit.",
                "Add a test that fails without the change, commit it, then call done.",
            )),
            Self::Refuse("base-proof-passes-on-base") => Err(PackError::new(
                "The tests pass on the base, so they prove nothing.",
                "Add or strengthen a test that fails without the change, commit it, then call done.",
            )),
            Self::Refuse("base-proof-base-red") => Err(PackError::new(
                "The base commit's own tests fail, so failures cannot be told from the change's.",
                "Rebase onto a green base and start a new run, or stop this run.",
            )),
            Self::Refuse("base-proof-passes-at-head") => {
                let mut error = PackError::new(
                    "These new tests already pass, so they prove nothing about the extra work.",
                    "If the request asks for more than the commits do, make a test fail until `build` writes the code, then call done. If it does not, stop this run, commit these tests, and start again.",
                );
                error.kind = crate::ErrorKind::Refusal("base-proof-passes-at-head");
                Err(error)
            }
            Self::Refuse("base-proof-red-at-head") => {
                let mut error = PackError::new(
                    "The commits' own tests fail at their head, so a new test's failure cannot be told apart from theirs.",
                    "Make the commits' tests pass, commit, then stop this run and start again, or drop the request's extra work.",
                );
                error.kind = crate::ErrorKind::Refusal("base-proof-red-at-head");
                Err(error)
            }
            Self::Refuse(_) => Err(PackError::new(
                "The base proof timed out or was stopped by a signal; this is not proof.",
                "Fix the test command or reduce its runtime, then call done.",
            )),
        }
    }
}

/// Run C compares the saved head alone with the requested tests overlaid.
pub fn decide_with_head(
    tests_required: bool,
    test_count: usize,
    a: RunResult,
    b: RunResult,
    c: Option<(RunResult, RunResult)>,
) -> Decision {
    let decision = decide(tests_required, test_count, a, b);
    if !matches!(decision, Decision::Proof(_)) {
        return decision;
    }
    if let Some((base, with_tests)) = c {
        for (index, run) in [base, with_tests].into_iter().enumerate() {
            match run.exit {
                Exit::TimedOut => return Decision::Refuse("base-proof-timeout"),
                Exit::Signal => return Decision::Refuse("base-proof-signal"),
                Exit::Code(_) => {}
            }
            if index == 0 && base.exit != Exit::Code(0) {
                return Decision::Refuse("base-proof-red-at-head");
            }
        }
        if with_tests.exit == Exit::Code(0) {
            return Decision::Refuse("base-proof-passes-at-head");
        }
    }
    decision
}

/// Pure outcome table, shared with the in-process conformance vectors.
pub fn decide(tests_required: bool, test_count: usize, a: RunResult, b: RunResult) -> Decision {
    if !tests_required {
        return Decision::Proof("no-tests-required");
    }
    if test_count == 0 {
        return Decision::Refuse("base-proof-no-tests");
    }
    for (index, run) in [a, b].into_iter().enumerate() {
        match run.exit {
            Exit::TimedOut => return Decision::Refuse("base-proof-timeout"),
            Exit::Signal => return Decision::Refuse("base-proof-signal"),
            Exit::Code(_) => {}
        }
        // A red base takes precedence over a Run B that must not be run.
        if index == 0 && a.exit != Exit::Code(0) {
            return Decision::Refuse("base-proof-base-red");
        }
    }
    if b.exit == Exit::Code(0) {
        Decision::Refuse("base-proof-passes-on-base")
    } else {
        Decision::Proof(if b.reported_test_failure {
            "test-report"
        } else {
            "no-test-report"
        })
    }
}

/// Structured evidence only: command output remains in the run's log files.
#[derive(Debug)]
pub struct Proof {
    base: String,
    head: String,
    command: Option<String>,
    scope: Option<Vec<String>>,
    tests: Vec<String>,
    run_a: Option<i32>,
    run_b: Option<i32>,
    run_c: Option<(i32, i32)>,
    kind: &'static str,
}
impl Proof {
    pub fn evidence(&self) -> Value {
        let scrub = |s: &str| adlc_evidence::scrub(s, &[]);
        json!({"schema":"adlc.base-proof/1", "base":self.base, "head":self.head,
            "command":self.command.as_deref().map(scrub),
            "scope":self.scope.as_ref().map(|paths| json!({"command":self.command.as_deref().map(scrub), "paths":paths.iter().map(|p| scrub(p)).collect::<Vec<_>>()})),
            "testPaths":self.tests.iter().take(200).map(|p| scrub(p)).collect::<Vec<_>>(),
            "testPathCount":self.tests.len(), "runA":self.run_a, "runB":self.run_b,
            "runC":self.run_c.map(|(base, with_tests)| json!({"base":base,"withTests":with_tests})), "kind":self.kind})
    }
}

/// The core supplies its checked merge-base and the same frozen context as test-first.
pub fn check(ctx: &Ctx, base: &str) -> Result<Proof, PackError> {
    freeze::verify_ticket(ctx.top, ctx.run, ctx.run_dir)?;
    if freeze::Frozen::load(ctx.run_dir)?.is_some() {
        Record::load(ctx.run_dir)?.verify_at(ctx)?;
    }
    let ticket_path = format!(".adlc/changes/{}/ticket.json", ctx.run);
    let ticket =
        adlc_ticket::ticket::load(&ctx.top.join(&ticket_path), ctx.run).map_err(steps::problems)?;
    let packs = manifest::builtin()?;
    config::static_checks(ctx.top, packs)?;
    let base = tree::resolve(ctx.top, base)?;
    let head = tree::resolve(ctx.top, "HEAD")?;
    let mut proof = Proof {
        base,
        head,
        command: None,
        scope: None,
        tests: Vec::new(),
        run_a: None,
        run_b: None,
        run_c: None,
        kind: "no-tests-required",
    };
    let head_run = if let Some(work) = &ctx.existing_work {
        if work.intent_source == "request" {
            let diff = adlc_signals::diff_between(ctx.top, &work.head, &proof.head)
                .map_err(|e| error(format!("Cannot read new request test paths: {e}.")))?;
            let mut paths = BTreeSet::new();
            for file in diff.files {
                if let adlc_signals::Status::Renamed { from } = file.status {
                    paths.insert(from);
                }
                paths.insert(file.path);
            }
            let tests: Vec<_> = paths
                .into_iter()
                .filter(|path| packs.iter().any(|pack| pack.is_test(path)))
                .collect();
            (!tests.is_empty()).then_some((&work.head, tests))
        } else {
            None
        }
    } else {
        None
    };
    if head_run.is_none() && !ctx.tests_required && ticket["tests"]["required"] == false {
        steps::freeze_without_tests(ctx, &ticket)?;
        return Ok(proof);
    }
    let diff = adlc_signals::diff_between(ctx.top, &proof.base, &proof.head)
        .map_err(|e| error(format!("Cannot read base-proof paths: {e}.")))?;
    let has_live_test = diff.files.iter().any(|file| {
        file.status != adlc_signals::Status::Deleted
            && packs.iter().any(|pack| pack.is_test(&file.path))
    });
    let mut paths = BTreeSet::new();
    for file in diff.files {
        if let adlc_signals::Status::Renamed { from } = file.status {
            paths.insert(from);
        }
        paths.insert(file.path);
    }
    let paths: Vec<_> = paths.into_iter().collect();
    proof.tests = paths
        .iter()
        .filter(|p| packs.iter().any(|pack| pack.is_test(p)))
        .cloned()
        .collect();
    let dummy = RunResult {
        exit: Exit::Code(1),
        reported_test_failure: false,
    };
    if proof.tests.is_empty() {
        decide(true, 0, dummy, dummy).accepted()?;
    }
    if !has_live_test {
        return Err(PackError::new(
            "No changed test file still exists at HEAD.",
            "Add or keep a test that fails without the change, commit it, then call done.",
        ));
    }
    let selected = steps::selected_test(ctx.top, &paths)?;
    proof.command = Some(selected.command.clone());
    proof.scope = selected.paths;
    let mut tree = tree::Tree::new(ctx.top, &proof.base, &proof.head, &proof.tests)?;
    // Check before Run A as well as before overlay: no proof can follow a link.
    tree.validate_tests(&proof.tests)?;
    let mut frozen_paths = proof.tests.clone();
    frozen_paths.extend(steps::config_freeze(ctx));
    frozen_paths.push(ticket_path);
    let frozen = freeze::freeze_with_deletions(ctx.top, &frozen_paths)?;
    let run = |tree: &tree::Tree, id: &str| {
        let limits = steps::limits(ctx, "base-proof", id)?;
        let target = tree.cargo_target()?;
        command::run_with_env(
            &tree.path(),
            &selected.command,
            None,
            &limits,
            &[("CARGO_TARGET_DIR", target.as_os_str())],
        )
    };
    let a = run(&tree, "run-a")?;
    let a = RunResult {
        exit: a.exit,
        reported_test_failure: false,
    };
    if a.exit != Exit::Code(0) {
        decide(true, proof.tests.len(), a, dummy).accepted()?;
    }
    tree.verify_tree(&proof.tests, false)?;
    tree.fresh()?;
    tree.overlay(&proof.tests)?;
    let b = run(&tree, "run-b")?;
    tree.verify_tree(&proof.tests, true)?;
    let b = RunResult {
        exit: b.exit,
        reported_test_failure: crate::mutation::test_report::reports_failed_test(&b.tail),
    };
    proof.kind = decide(true, proof.tests.len(), a, b).accepted()?;
    if let Some((head, tests)) = head_run {
        let mut tree = tree::Tree::new(ctx.top, head, &proof.head, &tests)?;
        tree.validate_tests(&tests)?;
        let c1 = run(&tree, "run-c1")?;
        let c1 = RunResult {
            exit: c1.exit,
            reported_test_failure: false,
        };
        if c1.exit != Exit::Code(0) {
            decide_with_head(true, proof.tests.len(), a, b, Some((c1, dummy))).accepted()?;
        }
        tree.verify_tree(&tests, false)?;
        tree.fresh()?;
        tree.overlay(&tests)?;
        let c2 = run(&tree, "run-c2")?;
        tree.verify_tree(&tests, true)?;
        let c2 = RunResult {
            exit: c2.exit,
            reported_test_failure: crate::mutation::test_report::reports_failed_test(&c2.tail),
        };
        decide_with_head(true, proof.tests.len(), a, b, Some((c1, c2))).accepted()?;
        tree.validate_tests(&tests)?;
        if let (Exit::Code(base), Exit::Code(with_tests)) = (c1.exit, c2.exit) {
            proof.run_c = Some((base, with_tests));
        }
    }
    tree.validate_tests(&proof.tests)?;
    if !freeze::drift(ctx.top, &frozen).is_empty() {
        return Err(
            error("Frozen tests or config changed while base-proof ran.")
                .with_cause("frozen-changed"),
        );
    }
    frozen.save(ctx.top, ctx.run_dir)?;
    proof.run_a = match a.exit {
        Exit::Code(n) => Some(n),
        _ => None,
    };
    proof.run_b = match b.exit {
        Exit::Code(n) => Some(n),
        _ => None,
    };
    Ok(proof)
}
fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Restore the committed tests and config, remove symlinks from test paths, then call done.",
    )
}
