//! A failed base run at `base-proof` goes on (contract §6, "`base-proof`: a failed base run
//! goes on").
//!
//! Under `test.onFailure: "flag"`, a base run that gives no proof never asks the owner and
//! never stops the run. ADLC accepts the note that `base-proof` saved, spends no try, and
//! opens the next step. `build` repairs the failure. When the checks of `build` pass, ADLC
//! runs the base proof once more. A proof records the `base-proof` statement as `pass`. No
//! proof, or a `build` that ADLC flags, records it as `fail` with `flagged: true`.

use super::{Engine, now_millis, state_io};
use crate::git::Repo;
use crate::refusal::Refusal;
use crate::state::{self, CountedRefusal, RefusalFacts, RunState, WaitingFor};
use crate::statements::CleanHead;
use crate::steps::{CheckCtx, Outcome};
use serde_json::json;

impl Engine {
    /// Accepts the note of the failed base run at `base-proof` and opens the next step, with no
    /// try and no question. Returns the agent's next action, or `None` when the run keeps its
    /// earlier path: a note that ADLC already accepted, a run with no `build` after the open
    /// step, or a log that ADLC cannot write.
    pub(super) fn note_base_proof(
        &self,
        st: &mut RunState,
        repo: &Repo,
        cause: &str,
        facts: &RefusalFacts,
    ) -> Option<String> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        if adlc_packs::base_note::accepted(&dir).is_some()
            || !crate::test_report::later_steps(repo, st)
                .iter()
                .any(|step| step == "build")
        {
            return None;
        }
        if adlc_packs::base_note::current(&dir).is_none() {
            adlc_packs::base_note::save(
                &dir,
                &adlc_packs::base_note::Failure {
                    cause,
                    command: facts.command.as_deref().unwrap_or_default(),
                    exit: "a failure",
                    log: facts.logs.first().map_or("", String::as_str),
                    tests: &facts.tests,
                },
            );
        }
        if !adlc_packs::base_note::accept(&dir) {
            return None;
        }
        let note = adlc_packs::base_note::accepted(&dir)?;
        let tests = adlc_packs::base_note::tests(&note);
        state::append_log(
            &dir,
            &json!({"ts":now_millis(),"event":"base-proof-noted","by":"core","step":"base-proof","cause":cause,"tests":tests,"command":note["command"]}),
        )
        .ok()?;
        let step = "base-proof";
        st.flail.remove(step);
        st.rerun_failures.remove(step);
        st.nudges.remove(step);
        st.waits.remove(step);
        st.setup_refusals.remove(step);
        st.plan_problems.remove(step);
        st.tried.remove(step);
        st.counted_refusal = None;
        st.open += 1;
        st.waiting_for = WaitingFor::Agent;
        let next_step = state::step_id(&dir, st.open).unwrap_or_else(|| "pull-request".into());
        Some(format!(
            "ADLC noted the failed base run of step `base-proof` and went on to step `{next_step}`. It asks the owner nothing and spent no try, so wait for no reply. Call next and do the work of step `{next_step}`: it repairs the noted failure. ADLC then runs the base proof once more."
        ))
    }

    /// Settles the accepted note when `build` ends, before the statement of `build`. After a
    /// `build` that passed, ADLC runs the base proof once more: a proof records `base-proof`
    /// as `pass`. Otherwise ADLC records `base-proof` as `fail` with `flagged: true` and goes
    /// on. Returns whether a note was settled.
    pub(super) fn settle_base_note(
        &self,
        st: &mut RunState,
        repo: &Repo,
        build_passed: bool,
        clean: Option<&CleanHead<'_>>,
    ) -> Result<bool, Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let Some(note) = adlc_packs::base_note::accepted(&dir) else {
            return Ok(false);
        };
        let own_clean;
        let clean = match clean {
            Some(clean) => clean,
            None => {
                own_clean = crate::statements::clean_head(repo, "base-proof")?;
                &own_clean
            }
        };
        let mut problem = None;
        if build_passed {
            let rerun = self
                .table
                .steps()
                .iter()
                .find(|step| step.id == "base-proof")
                .map(|step| step.check);
            if let Some(check) = rerun {
                let ctx = CheckCtx {
                    eval: self.eval.as_ref(),
                    top: &repo.top,
                    run: &st.run,
                    folder: st.folder(),
                    state_dir: &dir,
                    answers: &st.answers,
                    on_done: true,
                };
                match check(&ctx) {
                    Outcome::Pass => {
                        crate::statements::record(
                            repo,
                            st,
                            "base-proof",
                            &self.table,
                            Some(clean),
                            self.eval.as_ref(),
                            None,
                        )?;
                        adlc_packs::base_note::clear(&dir);
                        state::append_log(
                            &dir,
                            &json!({"ts":now_millis(),"event":"base-proof-proved","by":"core","step":"base-proof"}),
                        )
                        .map_err(|e| state_io(&dir, &e))?;
                        return Ok(true);
                    }
                    Outcome::NotReady { message, .. } => problem = Some(message),
                    Outcome::Refused(refusal) => problem = Some(refusal.message),
                    _ => {}
                }
            }
        }
        let tests = adlc_packs::base_note::tests(&note);
        let command = note["command"]
            .as_str()
            .filter(|command| !command.is_empty())
            .map(str::to_owned);
        let mut message = if build_passed {
            "The base run of `base-proof` failed, ADLC noted it, and `build` passed, but the base proof gave no proof when ADLC ran it again.".to_owned()
        } else {
            "The base run of `base-proof` failed, ADLC noted it, and `build` did not repair it."
                .to_owned()
        };
        if let Some(problem) = problem {
            message.push(' ');
            message.push_str(&problem);
        }
        let saved = st.counted_refusal.take();
        st.counted_refusal = Some(CountedRefusal {
            step: "base-proof".into(),
            message,
            next: String::new(),
            code: Some("not-ready".into()),
            fingerprint: None,
            facts: Some(RefusalFacts {
                cause: note["cause"].as_str().map(str::to_owned),
                tests: tests.clone(),
                command: command.clone(),
                ..RefusalFacts::default()
            }),
        });
        let recorded = crate::test_report::continued_failure_record(
            repo,
            st,
            "base-proof",
            None,
            "ADLC",
            true,
            None,
        )
        .and_then(|record| {
            crate::statements::record_continued_failure(
                repo,
                st,
                "base-proof",
                &self.table,
                Some(clean),
                self.eval.as_ref(),
                &record,
            )
            .map(|_| record)
        });
        st.counted_refusal = saved;
        let record = recorded?;
        let first = !Self::failure_was_flagged(&dir);
        state::append_log(
            &dir,
            &json!({"ts":now_millis(),"event":"failure-flagged","by":"core","step":"base-proof","cause":record.cause,"tests":record.tests,"command":record.command,"first":first}),
        )
        .map_err(|e| state_io(&dir, &e))?;
        adlc_packs::base_note::clear(&dir);
        Ok(true)
    }
}
