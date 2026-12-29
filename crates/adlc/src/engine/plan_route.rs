//! The route of a plan need inside a feedback round (contract §6, "Plan revision in a
//! feedback round"). This module connects the pure [`crate::plan_route`] table to the
//! engine: it logs each route, starts the revision, gives the automatic retry round, and
//! asks the owner only when no rule decides or a bound is reached.

use super::*;
use crate::plan_route::{self, Decision, Facts, Route, SOURCE};
use crate::round_scope::{PLAN_CAUSE, PLAN_EDITED_CAUSE, PlanNeed};

impl Engine {
    /// The needs and picked items of the active round at the open `build`, with `cause` as a
    /// fallback when the need scan finds nothing.
    pub(super) fn round_plan_facts(
        &self,
        st: &RunState,
        repo: &Repo,
        cause: Option<&str>,
    ) -> Option<(Vec<PlanNeed>, Vec<Value>)> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let round = crate::reopen::latest_round(&dir)?;
        if round["build"].as_u64() != Some(st.open as u64) {
            return None;
        }
        let mut needs =
            crate::round_scope::plan_needs(&repo.top, &dir, &st.run, st.open, self.eval.as_ref());
        if needs.is_empty() {
            match cause {
                Some(PLAN_EDITED_CAUSE) => needs.push(PlanNeed::PlanEdited),
                Some(PLAN_CAUSE) => needs.push(PlanNeed::AppendixFailed),
                _ => return None,
            }
        }
        Some((needs, crate::reopen::round_items(&dir)))
    }

    /// Counts the round's automatic tries and revisions as the route does.
    pub(super) fn round_plan_counts(dir: &Path) -> (u32, u32) {
        crate::reopen::round_plan_counts(dir)
    }

    /// Logs one `plan-route` decision with ADLC as its source.
    pub(super) fn log_plan_route(
        &self,
        dir: &Path,
        route: Route,
        row: &str,
        needs: &[PlanNeed],
        report_item: Option<&str>,
        verdict: Option<&str>,
    ) -> Result<(), Refusal> {
        let lines: Vec<String> = needs.iter().map(PlanNeed::line).collect();
        let mut event = json!({
            "ts": now_millis(),
            "event": plan_route::LOG_EVENT,
            "by": SOURCE,
            "route": route.as_str(),
            "row": row,
            "needs": lines,
        });
        if let Some(item) = report_item {
            event["reportItem"] = json!(item);
        }
        if let Some(verdict) = verdict {
            event["verdict"] = json!(verdict);
        }
        state::append_log(dir, &event).map_err(|error| {
            Refusal::new(
                "state-io",
                format!("Cannot record the plan route in the run log: {error}."),
                "Make the run folder writable, then call done again.",
            )
        })
    }

    /// The bound for the round's plan need, when a limit or a spent automatic round decides.
    pub(super) fn plan_route_bound(
        &self,
        st: &RunState,
        repo: &Repo,
        dir: &Path,
        cause: &str,
    ) -> Option<Decision> {
        let (retries, revisions) = crate::reopen::round_plan_counts(dir);
        let limits = crate::stop_point::limits(repo, st);
        let cost = limits
            .max_cost_usd
            .and_then(|_| crate::stop_point::cost(repo, st));
        let key = crate::stop_point::cause_key("build", Some(cause));
        let input = plan_route::Bound {
            retries,
            revisions,
            cause_rounds: crate::stop_point::cause_rounds(st, &key),
            run_rounds: crate::stop_point::run_rounds(st),
            limits,
            cost: cost.map(|cost| plan_route::Cost {
                value: cost.value,
                complete: cost.complete,
            }),
        };
        plan_route::bound(&input)
    }

    /// Records the change request of an automatic plan revision, queues `plan-approval`
    /// before the round's build, and counts the revision.
    pub(super) fn start_round_revision(
        &self,
        st: &mut RunState,
        repo: &Repo,
        needs: &[PlanNeed],
        report: Option<&str>,
        row: &str,
    ) -> Result<(), Refusal> {
        self.start_round_revision_by(st, repo, needs, report, row, SOURCE)
    }

    /// [`Engine::start_round_revision`] with `by` as the source: `core` for the automatic
    /// route or `owner` for the owner's answer on the handover.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_round_revision_by(
        &self,
        st: &mut RunState,
        repo: &Repo,
        needs: &[PlanNeed],
        report: Option<&str>,
        row: &str,
        by: &str,
    ) -> Result<(), Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let cause = crate::round_scope::plan_revision_cause(needs);
        let lines: Vec<String> = needs.iter().map(PlanNeed::line).collect();
        if by == SOURCE {
            crate::signals::reopen_plan_before_build_round(
                repo,
                st,
                &self.table,
                cause,
                &lines,
                row,
            )?;
        } else {
            crate::signals::reopen_plan_before_build_round_by(
                repo,
                st,
                &self.table,
                cause,
                &lines,
                row,
                by,
            )?;
        }
        let test_first: Vec<String> = needs
            .iter()
            .filter_map(|need| match need {
                PlanNeed::TestFirstChanged(path) => Some(path.clone()),
                _ => None,
            })
            .collect();
        if !test_first.is_empty()
            && let Some(mut round) = crate::reopen::latest_round(&dir)
        {
            round["planRevision"]["testFirst"] = json!(test_first);
            state::save_json_atomic(&dir, crate::reopen::ROUND_FILE, &round).map_err(|error| {
                Refusal::new(
                    "state-io",
                    format!("Cannot save the feedback round: {error}."),
                    "Make the run folder writable, then retry done.",
                )
            })?;
        }
        self.packet(st, repo)?;
        let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
        let round = crate::reopen::latest_round(&dir).unwrap_or(Value::Null);
        let stored_report = round["planRoute"]["report"].as_str().map(str::to_owned);
        let report = report.or(stored_report.as_deref());
        let request = if by == SOURCE {
            crate::round_scope::plan_change_request(&round, &lines, report)
        } else {
            crate::round_scope::owner_plan_change_request(
                &round,
                &lines,
                report.unwrap_or_default(),
            )
        };
        crate::away::record_plan_change(&dir, &covered, st, request).map_err(|error| {
            Refusal::new(
                "state-io",
                format!("Cannot record the plan change for the round: {error}."),
                "Make the run folder writable, then call next.",
            )
        })?;
        if by == SOURCE {
            let key = crate::stop_point::cause_key("build", Some(cause));
            crate::stop_point::take_round(st, &key);
        }
        let (retries, _) = crate::reopen::round_plan_counts(&dir);
        crate::reopen::set_round_plan_counts(&dir, retries, 1)?;
        Ok(())
    }

    /// Gives the round's one automatic retry round and logs the auto-retry.
    fn give_plan_route_round(
        &self,
        st: &mut RunState,
        dir: &Path,
        cause: &str,
        message: &str,
        next: &str,
    ) -> Result<Refusal, Refusal> {
        let (_, revisions) = crate::reopen::round_plan_counts(dir);
        crate::reopen::set_round_plan_counts(dir, 1, revisions)?;
        let key = crate::stop_point::cause_key("build", Some(cause));
        crate::stop_point::take_round(st, &key);
        st.flail.remove("build");
        st.rerun_failures.remove("build");
        st.waits.remove("build");
        st.plan_problems.remove("build");
        st.tried.remove("build");
        Self::log_auto_retry(
            dir,
            "build",
            "not-ready",
            Some(cause),
            crate::stop_point::StopPath::Tries,
        )
        .map_err(|error| {
            Refusal::new(
                "state-io",
                format!("Cannot record the automatic retry in the run log: {error}."),
                "Make the run folder writable, then call done again.",
            )
        })?;
        let note = Self::auto_retry_note("build");
        Ok(Refusal::new(
            "not-ready",
            message.to_owned(),
            format!("{next} {note}"),
        ))
    }

    /// Opens today's owner question for a plan need: `revise plan`, `retry` and `stop`, or
    /// only `retry` and `stop` for plan files that the builder edited.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ask_plan_route_owner(
        &self,
        st: &mut RunState,
        repo: &Repo,
        dir: &Path,
        cause: &str,
        message: &str,
        failed_facts: Option<&state::RefusalFacts>,
        report: Option<&str>,
    ) -> Result<Refusal, Refusal> {
        if let Some(report) = report
            && let Some(mut round) = crate::reopen::latest_round(dir)
        {
            if !round["planRoute"].is_object() {
                round["planRoute"] = json!({});
            }
            round["planRoute"]["report"] = json!(report);
            state::save_json_atomic(dir, crate::reopen::ROUND_FILE, &round).map_err(|error| {
                Refusal::new(
                    "state-io",
                    format!("Cannot save the feedback round: {error}."),
                    "Make the run folder writable, then call done again.",
                )
            })?;
        }
        let mut facts =
            handover::facts_now(&repo.top, dir, "build", "not-ready", None, now_millis());
        facts.cause = Some(cause.into());
        if let Some(saved) = failed_facts {
            facts.tests = saved.tests.clone();
            facts.logs = saved.logs.clone();
            facts.command = saved.command.clone();
            facts.command_ms = saved.command_ms;
            facts.owner_fix = saved.owner_fix.clone();
        }
        let intro = handover::tries_sentence("build", Some(cause), FLAIL_LIMIT);
        let text = handover::question(&intro, message, &facts, "give the agent 3 more tries.");
        let options = if cause == PLAN_EDITED_CAUSE {
            Self::retry_stop()
        } else {
            vec![
                "retry".into(),
                crate::file_reconcile::REVISE_PLAN.into(),
                "stop".into(),
            ]
        };
        let (id, text) = Self::open_handover_with(
            st,
            "build",
            text,
            options,
            state::Need::Decision,
            Some(cause),
            self.on_failure_setting(repo, st),
        );
        Ok(Refusal::new(
            "not-ready",
            message.to_owned(),
            Self::handover_next(st, &id, &text),
        ))
    }

    /// Handles a build refusal whose cause is a plan need inside a feedback round. Returns
    /// `None` when no feedback round is open at the build.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_build_plan_need(
        &self,
        st: &mut RunState,
        repo: &Repo,
        step: &str,
        code: &'static str,
        message: &str,
        next: &str,
        cause: &str,
    ) -> Result<Option<Refusal>, Refusal> {
        self.route_build_plan_need_with_repeated(st, repo, step, code, message, next, cause, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_build_plan_need_with_repeated(
        &self,
        st: &mut RunState,
        repo: &Repo,
        step: &str,
        code: &'static str,
        message: &str,
        next: &str,
        cause: &str,
        repeated: bool,
    ) -> Result<Option<Refusal>, Refusal> {
        if step != "build" || st.eval || self.eval.is_some() {
            return Ok(None);
        }
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let Some((needs, picked)) = self.round_plan_facts(st, repo, Some(cause)) else {
            return Ok(None);
        };
        let (retries, revisions) = crate::reopen::round_plan_counts(&dir);
        let decision = plan_route::route(&Facts {
            needs: &needs,
            picked: &picked,
            report_item: None,
            verdict: None,
            retries,
            revisions,
            repeated,
        });
        let mut facts = handover::facts_now(&repo.top, &dir, "build", code, None, now_millis());
        facts.cause = Some(cause.into());
        let failure = state::CountedRefusal {
            step: "build".into(),
            message: message.to_owned(),
            next: next.to_owned(),
            code: Some(code.into()),
            fingerprint: facts.tree.clone(),
            facts: Some(facts.clone()),
        };
        // Row 2 and a repeated done apply at the first done that finds them. A reached run
        // limit asks the owner before any automatic revision starts.
        if decision.route == Route::Revise && decision.row != "auto-round-fallback" {
            if let Some(bound) = self.plan_route_bound(st, repo, &dir, cause)
                && bound.route == Route::Ask
            {
                self.log_plan_route(&dir, Route::Ask, &bound.row, &needs, None, None)?;
                st.counted_refusal = Some(failure);
                return Ok(Some(self.ask_plan_route_owner(
                    st,
                    repo,
                    &dir,
                    cause,
                    message,
                    Some(&facts),
                    None,
                )?));
            }
            self.log_plan_route(&dir, Route::Revise, &decision.row, &needs, None, None)?;
            self.start_round_revision(st, repo, &needs, None, &decision.row)?;
            return Ok(Some(Refusal::new(
                code,
                message.to_owned(),
                "ADLC queued a plan approval for the round's plan revision. Call next to show the plan approval and dispatch the planner.",
            )));
        }
        // The builder keeps its tries. The automatic round fallback waits until the new tries
        // end, so the round gets its tries first.
        let count = st.flail.entry("build".to_string()).or_insert(0);
        *count += 1;
        let tries = *count;
        st.nudges.remove("build");
        if tries < FLAIL_LIMIT {
            st.counted_refusal = Some(failure);
            let route = if decision.route == Route::Revise {
                Route::Retry
            } else {
                decision.route
            };
            self.log_plan_route(&dir, route, &decision.row, &needs, None, None)?;
            return Ok(Some(Refusal::new(
                code,
                message.to_owned(),
                next.to_owned(),
            )));
        }
        // The tries ended. A reached bound asks the owner; one spent automatic round starts
        // the revision. Plan files that the builder edited ask with retry and stop only.
        if let Some(bound) = self.plan_route_bound(st, repo, &dir, cause) {
            match bound.route {
                Route::Ask => {
                    self.log_plan_route(&dir, Route::Ask, &bound.row, &needs, None, None)?;
                    st.counted_refusal = Some(failure);
                    return Ok(Some(self.ask_plan_route_owner(
                        st,
                        repo,
                        &dir,
                        cause,
                        message,
                        Some(&facts),
                        None,
                    )?));
                }
                Route::Revise if cause != PLAN_EDITED_CAUSE => {
                    self.log_plan_route(&dir, Route::Revise, &bound.row, &needs, None, None)?;
                    self.start_round_revision(st, repo, &needs, None, &bound.row)?;
                    return Ok(Some(Refusal::new(
                        code,
                        message.to_owned(),
                        "ADLC queued a plan approval for the round's plan revision. Call next to show the plan approval and dispatch the planner.",
                    )));
                }
                _ => {}
            }
        }
        if cause == PLAN_EDITED_CAUSE {
            if retries == 0 {
                self.log_plan_route(
                    &dir,
                    Route::Restore,
                    "restore-edited-plan",
                    &needs,
                    None,
                    None,
                )?;
                st.counted_refusal = Some(failure);
                return Ok(Some(
                    self.give_plan_route_round(st, &dir, cause, message, next)?,
                ));
            }
            self.log_plan_route(&dir, Route::Ask, "bounds-edited-plan", &needs, None, None)?;
            st.counted_refusal = Some(failure);
            return Ok(Some(self.ask_plan_route_owner(
                st,
                repo,
                &dir,
                cause,
                message,
                Some(&facts),
                None,
            )?));
        }
        if retries == 0 {
            self.log_plan_route(&dir, Route::Retry, &decision.row, &needs, None, None)?;
            st.counted_refusal = Some(failure);
            return Ok(Some(
                self.give_plan_route_round(st, &dir, cause, message, next)?,
            ));
        }
        // One automatic round is spent and no revision is: start the revision with no question.
        let row = "auto-round-fallback";
        self.log_plan_route(&dir, Route::Revise, row, &needs, None, None)?;
        self.start_round_revision(st, repo, &needs, None, row)?;
        Ok(Some(Refusal::new(
            code,
            message.to_owned(),
            "ADLC queued a plan approval for the round's plan revision. Call next to show the plan approval and dispatch the planner.",
        )))
    }

    /// Counts one try after the judge answered `agent-fix` on the report path, and runs the
    /// same fallback when the tries end.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn retry_plan_need_after_report(
        &self,
        st: &mut RunState,
        repo: &Repo,
        dir: &Path,
        cause: &str,
        message: &str,
        report: &str,
        decision: &Decision,
        needs: &[PlanNeed],
    ) -> Result<Refusal, Refusal> {
        let mut facts =
            handover::facts_now(&repo.top, dir, "build", "not-ready", None, now_millis());
        facts.cause = Some(cause.into());
        let failure = state::CountedRefusal {
            step: "build".into(),
            message: message.to_owned(),
            next: "Do that work inside the approved plan, commit it, then call done without `reason`. Report a blocker again only when the owner must decide or act.".into(),
            code: Some("blocker-agent-fix".into()),
            fingerprint: facts.tree.clone(),
            facts: Some(facts.clone()),
        };
        let count = st.flail.entry("build".to_string()).or_insert(0);
        *count += 1;
        let tries = *count;
        st.nudges.remove("build");
        if tries < FLAIL_LIMIT {
            let next = failure.next.clone();
            st.counted_refusal = Some(failure);
            self.log_plan_route(
                dir,
                Route::Retry,
                &decision.row,
                needs,
                None,
                Some("agent-fix"),
            )?;
            return Ok(Refusal::new(
                "blocker-agent-fix",
                "The judge found that the agent can remove this blocker without the owner.",
                next,
            ));
        }
        let (retries, _) = crate::reopen::round_plan_counts(dir);
        if let Some(bound) = self.plan_route_bound(st, repo, dir, cause) {
            match bound.route {
                Route::Ask => {
                    self.log_plan_route(
                        dir,
                        Route::Ask,
                        &bound.row,
                        needs,
                        None,
                        Some("agent-fix"),
                    )?;
                    st.counted_refusal = Some(failure);
                    return self.ask_plan_route_owner(
                        st,
                        repo,
                        dir,
                        cause,
                        message,
                        Some(&facts),
                        Some(report),
                    );
                }
                Route::Revise if cause != PLAN_EDITED_CAUSE => {
                    self.log_plan_route(
                        dir,
                        Route::Revise,
                        &bound.row,
                        needs,
                        None,
                        Some("agent-fix"),
                    )?;
                    self.start_round_revision(st, repo, needs, Some(report), &bound.row)?;
                    return Ok(Refusal::new(
                        "blocker-agent-fix",
                        message.to_owned(),
                        "ADLC queued a plan approval for the round's plan revision. Call next to show the plan approval and dispatch the planner.",
                    ));
                }
                _ => {}
            }
        }
        if cause == PLAN_EDITED_CAUSE || retries >= 1 {
            if cause == PLAN_EDITED_CAUSE && retries == 0 {
                self.log_plan_route(
                    dir,
                    Route::Restore,
                    "restore-edited-plan",
                    needs,
                    None,
                    None,
                )?;
                st.counted_refusal = Some(failure);
                return self.give_plan_route_round(
                    st,
                    dir,
                    cause,
                    message,
                    "Restore the plan files, commit them, then call done again.",
                );
            }
            let row = if cause == PLAN_EDITED_CAUSE {
                "bounds-edited-plan"
            } else {
                "auto-round-fallback"
            };
            let route = if cause == PLAN_EDITED_CAUSE {
                Route::Ask
            } else {
                Route::Revise
            };
            self.log_plan_route(dir, route, row, needs, None, Some("agent-fix"))?;
            if route == Route::Ask {
                st.counted_refusal = Some(failure);
                return self.ask_plan_route_owner(
                    st,
                    repo,
                    dir,
                    cause,
                    message,
                    Some(&facts),
                    Some(report),
                );
            }
            self.start_round_revision(st, repo, needs, Some(report), row)?;
            return Ok(Refusal::new(
                "blocker-agent-fix",
                message.to_owned(),
                "ADLC queued a plan approval for the round's plan revision. Call next to show the plan approval and dispatch the planner.",
            ));
        }
        self.log_plan_route(
            dir,
            Route::Retry,
            &decision.row,
            needs,
            None,
            Some("agent-fix"),
        )?;
        st.counted_refusal = Some(failure);
        self.give_plan_route_round(
            st,
            dir,
            cause,
            message,
            "Do that work inside the approved plan, commit it, then call done without `reason`.",
        )
    }
}
