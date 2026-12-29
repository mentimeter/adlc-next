//! Thin workflow adapter; the review crate owns packets and checks.
use crate::state::Question;
use crate::steps::{CheckCtx, Dispatch, DispatchInput, Outcome, Step};
use adlc_models::Provider;
use adlc_review::step::{self, Action, Context, Kind};

macro_rules! review_loop {
    () => {
        "Commit only the mayWrite paths it changed, with `git add -- <paths>` and then `git commit -m \"chore(adlc): record review answers\" -- <paths>`, each run alone from the repository root. Call done again, and repeat until the review passes. If done reports uncommitted-changes, commit those paths the same way and call done again. Relay only the owner questions that done returns, without deciding them yourself. If a subagent asks for leave or says it cannot finish, do not wait in chat: call done again, and done asks the owner when it must."
    };
}
const REVIEW_LOOP: &str = review_loop!();

/// The review instruction for the phase that the saved review state is in.
/// `None` keeps the step's start instruction: no review has started yet.
pub(crate) fn phase_instruction(dir: &std::path::Path) -> Option<String> {
    use adlc_review::state::Phase;
    let state = adlc_review::state::load(dir).ok().flatten()?;
    let lead = match state.phase {
        Phase::Reviewing => {
            "The review has started. Call done to run this round's reviewers. If done returns a dispatch, run it exactly as given in a fresh-context subagent."
        }
        Phase::Answering => {
            "Reviewers are waiting. Run the reviewer dispatch exactly as given in a fresh-context subagent. Do not change code yourself."
        }
        Phase::Dismissing => {
            "The verifier dismissed findings. Run the reviewer.dismissal dispatch exactly as given in a fresh-context subagent. It changes no code and writes one check for each dismissal."
        }
        Phase::Verifying => {
            "Reviewers raised findings. Run the verifier dispatch exactly as given in a fresh-context subagent. It changes no code and writes one verdict for each finding."
        }
        Phase::Fixing => {
            "The verifier confirmed findings. Run the fixer dispatch exactly as given in a fresh-context subagent. ADLC then sizes the fix and may dispatch reviewer.fix for it."
        }
        Phase::FixReviewing => {
            "A fix changed code. Run the reviewer.fix dispatch exactly as given in a fresh-context subagent. It reads only the diff of the fix and writes one answer."
        }
        Phase::Owner => {
            return Some(
                "The review needs an owner decision. Relay the owner question in this packet without deciding it yourself, then follow the next packet. If the packet has no question, call done. Do not dispatch a reviewer, the verifier or the fixer.".into(),
            );
        }
        Phase::Passed
            if adlc_review::step::eval_waits(dir, adlc_review::step::Kind::Review)
                .unwrap_or(false) =>
        {
            "The review passed, and the review eval of this change to team rules waits for reviewer trials. Dispatch every entry as given, each in a fresh-context subagent. Do not change code yourself."
        }
        Phase::Passed => {
            return Some(
                "The last review round passed. Call done: ADLC records the pass, or reviews only code that changed since. Do not dispatch a reviewer, the verifier or the fixer before done returns a dispatch.".into(),
            );
        }
        Phase::NotRun => {
            return Some(
                "The review could not run. Relay the owner question in this packet without deciding it yourself, then follow the next packet.".into(),
            );
        }
    };
    // Answers taken from the pre-review are already in their files, and ADLC commits them.
    let staged = if state.phase == Phase::Answering && !state.staged.is_empty() {
        format!(
            " ADLC took the answers of {} from the pre-review and committed them. If no dispatch is left, call done.",
            state
                .staged
                .iter()
                .map(|id| format!("reviewer.{id}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    } else {
        String::new()
    };
    Some(format!("{lead}{staged} {REVIEW_LOOP}"))
}

pub fn step() -> Step {
    Step {
        id: "review",
        instruction: concat!(
            "Call done to start the review. When done returns a dispatch, run it exactly as given in a fresh-context subagent: a reviewer, the verifier, the fix reviewer or the fixer. ",
            review_loop!()
        ),
        may_write: &[],
        why: "Independent reviewers check the change once; confirmed findings are fixed and ADLC's checks prove the fix.",
        check,
        dispatch: Some(dispatch),
    }
}
fn check(ctx: &CheckCtx) -> Outcome {
    // Every reviewer, the dismissal check and the review eval run through the harness
    // (contract §6, "Review: routes for reviewers"). A pinned gateway key does not change it.
    check_with_provider(ctx, None)
}

/// The step's check with an injected provider. `None` is the harness route.
pub fn check_with_provider(ctx: &CheckCtx, provider: Option<&dyn Provider>) -> Outcome {
    let result = || -> Result<Action, String> {
        if !ctx.on_done {
            return Ok(
                match crate::second_opinion_step::waiting_owner(ctx, "review")? {
                    Some(state) => Action::Owner(
                        state
                            .owner_reason
                            .unwrap_or_else(|| "Review needs the owner.".into()),
                    ),
                    None => Action::Continue,
                },
            );
        }
        let action = with_context(ctx, provider, |review, signals, plan| {
            advance(ctx, review, Kind::Review, signals, plan)
        });
        commit_pre_review_answers(ctx.top, ctx.state_dir, ctx.folder);
        action
    }();
    match result {
        Ok(Action::Pass) => Outcome::Pass,
        Ok(Action::Continue) => Outcome::Continue,
        Ok(Action::Waiting(message)) => Outcome::Waiting { message },
        Ok(Action::StaleVerdict { message, next }) => Outcome::WaitingRefusal { message, next },
        Ok(Action::WaitingForReviewers { message, next }) => {
            adlc_packs::trace::cause("reviewer-not-answered");
            Outcome::WaitingRefusal { message, next }
        }
        Ok(Action::Refused { message, next }) => Outcome::NotReady { message, next },
        Ok(Action::Owner(text)) => crate::second_opinion_step::handover("review", text),
        Ok(Action::NotRun) if ctx.answers.iter().any(|a| a.question == "not-run-review" && a.text.trim().eq_ignore_ascii_case("continue")) => Outcome::Pass,
        Ok(Action::NotRun) => Outcome::Ask { questions: vec![Question { id: "not-run-review".into(), text: "Review could not run without a provider key. Continue without review, or stop and configure the provider?".into(), options: vec!["continue".into(), "stop".into()], recommended: None, reason: None, ..Default::default() }] },
        Ok(Action::Failed) => {
            let failed = adlc_review::state::load(ctx.state_dir).ok().flatten().map_or_else(|| "The review state cannot be read to name them.".into(), |state| failed_reviewers(&state.results));
            not_ready(format!("Reviewers failed: {failed} Successful reviewers are saved. Call done to retry only failed reviewers."))
        },
        Err(message) => not_ready(message),
    }
}
/// Builds the review context of the run and calls `f` with it, the run signals and the
/// approved plan.
fn with_context<T>(
    ctx: &CheckCtx,
    provider: Option<&dyn Provider>,
    f: impl FnOnce(
        &Context,
        Option<&crate::signals::RunSignals>,
        Option<&adlc_ticket::approval::Covered>,
    ) -> Result<T, String>,
) -> Result<T, String> {
    let signals = crate::signals::load(ctx.state_dir).map_err(|r| r.message)?;
    // A packet never holds a merge's code that is not part of the change (contract §7.2,
    // "Rules for `done`: a merge in an open run").
    let retroactive = crate::state::load_from_dir(ctx.state_dir, ctx.run)
        .map(|st| st.retroactive.is_some())
        .unwrap_or(false);
    crate::run_merge::check(ctx.top, ctx.state_dir, retroactive)
        .map_err(|r| format!("{} {}", r.message, r.next))?;
    let base = signals
        .as_ref()
        .and_then(|s| s.base.clone())
        .map(Ok)
        .unwrap_or_else(|| adlc_packs::changes::base(ctx.state_dir).map_err(|e| e.to_string()))?;
    let reviewers = signals
        .as_ref()
        .map(|s| s.derived.reviewers.clone())
        .unwrap_or_else(adlc_review::reviewers::by_signal);
    let config =
        crate::models::load_for_review(ctx.top, &base, ctx.state_dir).map_err(|r| r.message)?;
    crate::signing::load(ctx.top).map_err(|r| r.message)?;
    // Reviewers and the fixer keep the run's own files as they are.
    let frozen = frozen_paths(ctx.folder);
    let may_write = vec!["**".into()];
    let signal_ids = signals.as_ref().map_or_else(Vec::new, |s| s.signals.ids());
    let plan = approved_plan(ctx.top, ctx.run, ctx.eval);
    let covered = || covered_approved(ctx.top, ctx.run, ctx.eval);
    // A tag raises the level only on production code. When the rules cannot be read, every
    // path counts, so the run keeps the raise.
    let production = crate::signals::production_check(ctx.top, ctx.state_dir, &base).ok();
    let fix_size = |from: &str, to: &str| {
        crate::fix_delta::size(ctx.top, ctx.state_dir, &base, ctx.folder, from, to)
    };
    f(
        &Context {
            top: ctx.top,
            run_dir: ctx.state_dir,
            run: ctx.run,
            folder: ctx.folder,
            base: &base,
            reviewers,
            may_write,
            frozen,
            changed_checks: crate::build_steps::checks_changed_after_approval(ctx),
            plan_warnings: crate::planning::plan_warnings(ctx),
            deferred_checks: crate::build_steps::deferred_checks(ctx),
            signals: signal_ids,
            config: &config,
            provider,
            autofix: crate::second_opinion_step::run_autofix(ctx),
            covered: Some(&covered),
            production: production
                .as_ref()
                .map(|check| check as &dyn Fn(&str) -> bool),
            fix_size: Some(&fix_size),
            eval: ctx.eval.is_some(),
        },
        signals.as_ref(),
        plan.as_ref(),
    )
}

/// The subject of the commit that records reviewer answers.
pub(crate) const ANSWERS_SUBJECT: &str = "chore(adlc): record review answers";

/// Folds consecutive unpushed, unstated `chore(adlc): record review answers` commits at the tip
/// of the run branch into one commit with the same tree (contract §6, review answers). Keeps
/// the pull request's commit list readable when several reviewers, the verifier, dismissal and
/// fix-review commit answers in sequence. Never rewrites a pushed commit, a commit covered by a
/// statement, the run base, a merge commit, or a commit that changed anything outside foldable
/// run files under `.adlc/changes/{folder}/`. Best effort: any Git or signing failure leaves the
/// branch unchanged. Returns whether it folded commits.
pub(crate) fn fold_answer_commits(
    top: &std::path::Path,
    dir: &std::path::Path,
    st: &crate::state::RunState,
) -> bool {
    if st.eval {
        return false;
    }
    let Some(branch) = st.branch.as_deref() else {
        return false;
    };
    let reference = format!("refs/heads/{branch}");
    let git_read = |args: &[&str]| -> Option<Vec<u8>> {
        let mut command = adlc_evidence::git_read_command(top).ok()?;
        command.args(args);
        let out = adlc_evidence::git_output(&mut command, &[]).ok()?;
        out.status.success().then_some(out.stdout)
    };
    let git_text = |args: &[&str]| -> Option<String> {
        String::from_utf8(git_read(args)?)
            .ok()
            .map(|s| s.trim().to_owned())
    };
    if git_text(&["symbolic-ref", "-q", "HEAD"]).as_deref() != Some(reference.as_str()) {
        return false;
    }
    let Some(tip) = git_text(&["rev-parse", "--verify", "HEAD^{commit}"]) else {
        return false;
    };
    let Ok(chain) = adlc_evidence::read_chain(top, &st.run) else {
        return false;
    };
    let mut protected = std::collections::BTreeSet::new();
    for (_, bytes) in chain {
        let Ok(statement) = serde_json::from_slice::<adlc_evidence::Statement>(&bytes) else {
            return false;
        };
        for subject in statement.subject {
            protected.insert(subject.digest.git_commit);
        }
    }
    if let Ok(base) = adlc_packs::changes::base(dir) {
        protected.insert(base);
    }
    if let Some(pushed) = &st.branch_pushed {
        protected.insert(pushed.clone());
    }
    if let Some(draft) =
        crate::pull_request_step::early_draft::stored(dir).and_then(|record| record.commit)
    {
        protected.insert(draft);
    }
    let is_pushed = |commit: &str| -> bool {
        git_read(&[
            "for-each-ref",
            "--count=1",
            "--contains",
            commit,
            "refs/remotes/origin/",
        ])
        .is_none_or(|out| !out.is_empty())
    };
    let prefix = format!(".adlc/changes/{}/", st.folder());
    let answer_parent = |commit: &str| -> Option<String> {
        if git_text(&["log", "-1", "--format=%s", "--end-of-options", commit]).as_deref()
            != Some(ANSWERS_SUBJECT)
        {
            return None;
        }
        let parents = git_text(&[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            commit,
        ])?;
        let [id, parent] = parents.split(' ').collect::<Vec<_>>()[..] else {
            return None;
        };
        let raw = git_read(&[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
            parent,
            id,
        ])?;
        let mut fields = raw.split(|b| *b == 0).filter(|field| !field.is_empty());
        let mut entries = 0usize;
        while let Some(header) = fields.next() {
            let header = std::str::from_utf8(header).ok()?;
            let path = std::str::from_utf8(fields.next()?).ok()?;
            let [old_mode, new_mode, _, _, _] = header
                .trim_start_matches(':')
                .split(' ')
                .collect::<Vec<_>>()[..]
            else {
                return None;
            };
            if !matches!(old_mode, "000000" | "100644") || !matches!(new_mode, "000000" | "100644")
            {
                return None;
            }
            let name = path
                .strip_prefix(&prefix)
                .filter(|name| !name.contains('/'))?;
            if !adlc_evidence::run_data::folds(name) {
                return None;
            }
            entries += 1;
        }
        (entries > 0).then(|| parent.to_owned())
    };
    let mut current = tip.clone();
    let mut base_parent = tip.clone();
    let mut count = 0usize;
    while !protected.contains(&current) && !is_pushed(&current) {
        let Some(parent) = answer_parent(&current) else {
            break;
        };
        count += 1;
        base_parent = parent.clone();
        current = parent;
    }
    if count < 2 {
        return false;
    }
    let Some(tree) = git_text(&["rev-parse", "--verify", &format!("{tip}^{{tree}}")]) else {
        return false;
    };
    let sign = crate::git::git_input(top, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == "true");
    if sign && adlc_evidence::signing_programs(top).is_err() {
        return false;
    }
    let git_write = |args: &[&str]| -> Option<String> {
        let mut command = adlc_evidence::git_write_command(top).ok()?;
        command.args(args);
        let out = adlc_evidence::git_output(&mut command, &[]).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let Some(folded) = git_write(&[
        "commit-tree",
        if sign { "-S" } else { "--no-gpg-sign" },
        &tree,
        "-p",
        &base_parent,
        "-m",
        ANSWERS_SUBJECT,
    ]) else {
        return false;
    };
    git_write(&[
        "update-ref",
        "-m",
        ANSWERS_SUBJECT,
        &reference,
        &folded,
        &tip,
    ])
    .is_some()
}

/// Commits the round-1 answer files that ADLC took from the pre-review, so `done` does
/// not refuse them as uncommitted changes (contract §6, "`mutation`: pre-review"). It commits
/// only those files, each only when it differs from `HEAD`, with the person's own Git config.
/// It commits nothing when the repository's `commit.subjectPattern` refuses the subject. Any
/// Git failure leaves the files for the agent to commit. Returns whether it made a commit.
pub(crate) fn commit_pre_review_answers(
    top: &std::path::Path,
    state_dir: &std::path::Path,
    folder: &str,
) -> bool {
    let Some(state) = adlc_review::state::load(state_dir).ok().flatten() else {
        return false;
    };
    let in_head = |path: &str| {
        adlc_evidence::git_read_command(top)
            .ok()
            .and_then(|mut command| {
                command.args(["cat-file", "blob", &format!("HEAD:{path}")]);
                adlc_evidence::git_output(&mut command, &[]).ok()
            })
            .filter(|output| output.status.success())
            .map(|output| output.stdout)
    };
    let paths: Vec<String> = state
        .staged
        .iter()
        .map(|id| format!(".adlc/changes/{folder}/review-r1-{id}.json"))
        .filter(|path| {
            std::fs::read(top.join(path)).is_ok_and(|bytes| in_head(path) != Some(bytes))
        })
        .collect();
    if paths.is_empty() {
        return false;
    }
    match crate::commit_subjects::pattern(top, state_dir) {
        Ok(None) => {}
        Ok(Some(pattern)) if pattern.is_match(ANSWERS_SUBJECT) => {}
        _ => return false,
    }
    let git = || adlc_evidence::git_publish_command(top).ok();
    let (Some(mut add), Some(mut commit)) = (git(), git()) else {
        return false;
    };
    add.args(["--literal-pathspecs", "add", "--"]).args(&paths);
    commit
        .args([
            "--literal-pathspecs",
            "commit",
            "--no-verify",
            "-m",
            ANSWERS_SUBJECT,
            "--",
        ])
        .args(&paths);
    [add, commit].iter_mut().all(|command| {
        let _refs = adlc_evidence::git_runs(command);
        command.output().is_ok_and(|output| output.status.success())
    })
}

/// The pre-review dispatches of `mutation`: read-only reviewers of the later `review` that
/// run while `mutation` runs. `drop` is the private folder outside the repository where they
/// write. Empty when the review would choose no reviewer other than `tests`, or when the
/// review state cannot be built (contract §6, "`mutation`: pre-review").
pub(crate) fn pre_review_dispatches(ctx: &CheckCtx, drop: &std::path::Path) -> Vec<Dispatch> {
    with_context(ctx, None, |review, _, _| {
        adlc_review::pre_review::prepare(review, drop)
    })
    .unwrap_or_default()
    .into_iter()
    .map(|handoff| Dispatch {
        role: handoff.role,
        model: handoff.model,
        effort: handoff.effort,
        brief: "{request}",
        input: Some(DispatchInput {
            label: "pre-review handoff",
            text: handoff.brief,
            file: handoff.file,
        }),
    })
    .collect()
}
/// Names every failed reviewer, with its saved error when there is one.
pub(crate) fn failed_reviewers(results: &[adlc_review::run::ReviewResult]) -> String {
    results
        .iter()
        .filter(|r| matches!(r.status, adlc_review::run::Status::Failed) || r.error.is_some())
        .map(|r| match r.error.as_deref().map(str::trim) {
            Some(error) if !error.is_empty() => format!("{}: {error}", r.id),
            _ => format!("{}: no error text was saved.", r.id),
        })
        .collect::<Vec<_>>()
        .join(" ")
}
/// The covered plan, when the owner approved it as it stands: `None` when the run has no plan
/// or no approval for it, and an error when ADLC cannot read either. A `design-change`
/// witness must quote it (contract §6, "Review: design changes").
pub(crate) fn covered_approved(
    top: &std::path::Path,
    run: &str,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Option<adlc_ticket::approval::Covered>, String> {
    let folder = crate::state::folder_at(top, run);
    let spec = top
        .join(".adlc")
        .join("changes")
        .join(folder)
        .join("spec.md");
    if !spec.exists() {
        return Ok(None);
    }
    let plan = crate::planning::covered_plan(top, run).map_err(|r| r.message)?;
    let approved = crate::planning::has_approval_for_digest(top, run, mode, &plan.hash())
        .map_err(|r| r.message)?;
    Ok(approved.then_some(plan))
}
fn approved_plan(
    top: &std::path::Path,
    run: &str,
    mode: Option<&crate::eval::EvalMode>,
) -> Option<adlc_ticket::approval::Covered> {
    let plan = crate::planning::covered_plan(top, run).ok()?;
    (plan.changed_tests.is_some()
        && crate::planning::has_approval_for_digest(top, run, mode, &plan.hash()).ok()?)
    .then_some(plan)
}

pub(crate) fn advance(
    ctx: &CheckCtx,
    review: &Context,
    kind: Kind,
    signals: Option<&crate::signals::RunSignals>,
    approved_plan: Option<&adlc_ticket::approval::Covered>,
) -> Result<Action, String> {
    let (reopen, run_config) = if let Some(signals) = signals {
        let st = crate::state::load_from_dir(ctx.state_dir, ctx.run).map_err(|e| e.message)?;
        let steps = &signals.derived.steps;
        (
            crate::signals::build_after_review(steps, st.open)
                && steps.iter().take(st.open).any(|id| id == kind.id()),
            steps
                .iter()
                .take(st.open)
                .any(|id| id == "build")
                .then_some(ctx.state_dir),
        )
    } else {
        (false, None)
    };
    // The fix did not cause failures in tests that fail the same way on the run base. The fix
    // goes on, and build after review records the failure (contract §6, "Tests that fail the
    // same way on the run base"). A run without build has no later check to record it, so it
    // keeps the usual failure.
    let rerun_result = |round: u8, result: Result<(), adlc_packs::PackError>| {
        match result {
        Err(e)
            if run_config.is_some()
                && e.cause == Some(adlc_packs::base_failures::REVIEW_CAUSE) =>
        {
            crate::state::append_log(
                ctx.state_dir,
                &serde_json::json!({
                    "event":"review-tests-failed-on-base", "ts":crate::engine::now_millis(),
                    "step":kind.id(), "round":round,
                    "message":adlc_review::scrub::evidence_text(&e.message),
                }),
            )
            .map_err(|e| format!("Cannot log the review test failure: {e}. Make the run folder writable, then call done."))
        }
        result => result.map_err(|e| {
            format!(
                "{} Fix the code or test setup without editing .adlc/config.json, spec.md or ticket.json, commit the fix, then call done.",
                adlc_review::scrub::evidence_text(&e.message)
            )
        }),
    }
    };
    let check_tests = |round: u8, paths: &[String]| -> Result<(), String> {
        // With `"related"` or `"auto"`, a rerun after build runs build's kept selection and
        // never a scope or whole command (contract §11.1, "One selection per tree"). Without a
        // kept selection, the rerun keeps its own rules and the log says why.
        let mut unavailable = None;
        let mut pack = crate::build_steps::pack_context(ctx);
        if run_config.is_some() {
            match adlc_packs::steps::review_selection(&pack).map_err(|e| e.to_string())? {
                Some(Ok(selection)) => {
                    crate::state::append_log(
                        ctx.state_dir,
                        &serde_json::json!({
                            "event":"review-test-scope", "ts":crate::engine::now_millis(),
                            "step":kind.id(), "round":round, "full":false,
                            "selection": selection.how(),
                            "commands":selection.commands.iter().map(|c| adlc_review::scrub::evidence_text(&c.command)).collect::<Vec<_>>(),
                            "broadTests":"ci",
                        }),
                    )
                    .map_err(|e| format!("Cannot log the review test commands: {e}. Make the run folder writable, then call done."))?;
                    return rerun_result(
                        round,
                        adlc_packs::steps::review_selected_tests(&pack, kind.id(), &selection),
                    );
                }
                Some(Err(reason)) => unavailable = Some(adlc_review::scrub::evidence_text(&reason)),
                None => {}
            }
        }
        let _ = crate::build_steps::statement_state(ctx, &mut pack);
        let at = run_config.map_or(
            adlc_packs::config::At::Worktree,
            adlc_packs::config::At::Run,
        );
        let Some(selected) =
            adlc_packs::steps::review_selected(&pack, paths, at).map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let commands: Vec<String> = selected.commands().into_iter().map(str::to_owned).collect();
        let mut entry = serde_json::json!({
            "event":"review-test-scope", "ts":crate::engine::now_millis(),
            "step":kind.id(), "round":round, "full":selected.paths.is_none(),
            "selectionUnavailable": unavailable,
            "commands":commands.iter().map(|c| adlc_review::scrub::evidence_text(c)).collect::<Vec<_>>(),
        });
        if adlc_packs::config::ci_checks(ctx.top, at)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            entry["broadTests"] = serde_json::json!("ci");
        }
        crate::state::append_log(ctx.state_dir, &entry)
        .map_err(|e| format!("Cannot log the review test commands: {e}. Make the run folder writable, then call done."))?;
        rerun_result(
            round,
            adlc_packs::steps::review_tests(&pack, kind.id(), &commands),
        )
    };
    // A feedback round sizes its reviewers and second opinion to its own change.
    if matches!(kind, Kind::Review | Kind::SecondOpinion)
        && let Ok(state) = crate::state::load_from_dir(ctx.state_dir, ctx.run)
    {
        let scope = crate::round_scope::current(ctx.top, ctx.state_dir, ctx.run, state.open);
        let value = scope.map(|scope| adlc_review::state::RoundScope {
            reviewers: if kind == Kind::Review {
                scope.work.reviewers
            } else {
                Vec::new()
            },
            record_only: kind == Kind::SecondOpinion && scope.work.second_opinion == "round-scoped",
        });
        let _ = step::set_round_scope(ctx.state_dir, kind, value);
    }
    step::advance_with_dispatch_proof(
        review,
        kind,
        approved_plan,
        reopen,
        &check_tests,
        step::Harness {
            dispatch_proof: reports_dispatch(ctx.state_dir),
            subagents: capability(ctx.state_dir, "subagents"),
        },
    )
}

/// Whether the run's harness reported `name` at start (contract §8).
fn capability(state_dir: &std::path::Path, name: &str) -> bool {
    std::fs::read(state_dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|state| state["capabilities"][name] == true)
}

/// Whether the run's harness reports the holder's subagent calls: it has a tool hook and
/// subagents. Only then can ADLC ask for such a call before it takes a reviewer answer
/// or a verdict file.
fn reports_dispatch(state_dir: &std::path::Path) -> bool {
    capability(state_dir, "toolHook") && capability(state_dir, "subagents")
}

fn not_ready(message: String) -> Outcome {
    let next = action(&message);
    Outcome::NotReady { message, next }
}
/// The recovery action of a review error: its last sentence. Review errors
/// name the problem first and end with the action to take.
pub(crate) fn action(message: &str) -> String {
    let message = message.trim();
    let body = message.strip_suffix('.').unwrap_or(message);
    match body.rfind(". ") {
        Some(at) => message[at + 2..].trim().to_string(),
        None => message.to_string(),
    }
}
pub fn dispatch(ctx: &CheckCtx) -> Option<Dispatch> {
    let handoff = step::dispatch(ctx.state_dir).ok()??;
    Some(Dispatch {
        role: handoff.role,
        model: handoff.model,
        effort: handoff.effort,
        brief: "{request}",
        input: Some(DispatchInput {
            label: "review handoff",
            text: handoff
                .brief
                .replace("{run}", ctx.run)
                .replace("{folder}", ctx.folder),
            file: handoff.file,
        }),
    })
}
/// Every reviewer dispatch of the round that waits for answers, for `review` or
/// `second-opinion`. The agent dispatches them in parallel (contract §6, "Review: routes for
/// reviewers").
pub fn reviewer_dispatches(ctx: &CheckCtx, step_id: &str) -> Vec<Dispatch> {
    let label = if step_id == "second-opinion" {
        "second-opinion handoff"
    } else {
        "review handoff"
    };
    step::reviewer_dispatches_kind(ctx.state_dir, step::Kind::for_step(step_id))
        .unwrap_or_default()
        .into_iter()
        .map(|handoff| Dispatch {
            role: handoff.role,
            model: handoff.model,
            effort: handoff.effort,
            brief: "{request}",
            input: Some(DispatchInput {
                label,
                text: handoff
                    .brief
                    .replace("{run}", ctx.run)
                    .replace("{folder}", ctx.folder),
                file: handoff.file,
            }),
        })
        .collect()
}
pub fn may_write(ctx: &CheckCtx) -> Vec<String> {
    step::may_write(ctx.state_dir, ctx.folder).unwrap_or_default()
}

pub(crate) fn why(
    top: &std::path::Path,
    dir: &std::path::Path,
    id: &str,
    run: &str,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<serde_json::Value, crate::refusal::Refusal> {
    use crate::refusal::Refusal;
    use adlc_review::choose::{Choice, Reason};
    if !adlc_review::reviewers::all()
        .iter()
        .any(|spec| spec.id == id)
        && !adlc_review::reviewers::is_practice_id(id)
    {
        return Err(Refusal::new(
            "unknown-reviewer",
            format!("`{id}` is not a reviewer."),
            format!(
                "Ask about one of: {}.",
                adlc_review::reviewers::all()
                    .iter()
                    .map(|s| format!("reviewer.{}", s.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    // Review-crate messages must use exactly "retry done" or "call done"
    // for the preview's retry-verb rewrite to work.
    let failure = |message: String| {
        Refusal::new(
            "review-state",
            message
                .replace("retry done", "retry why")
                .replace("call done", "call why"),
            "Follow the named recovery action, then retry why.",
        )
    };
    let (choices, selected) = match adlc_review::state::load(dir).map_err(failure)? {
        Some(state) => {
            let mut choices = state.chosen;
            // Older run files have no reasons. Do not re-evaluate their rules.
            if choices.is_empty() {
                choices = state
                    .reviewers
                    .iter()
                    .chain(state.history.iter().chain(&state.results).map(|r| &r.id))
                    .map(|id| Choice {
                        reviewer: id.clone(),
                        reasons: vec![Reason::Listed],
                    })
                    .collect();
            }
            (choices, "chosen")
        }
        None => {
            let signals = crate::signals::load(dir)?;
            if signals
                .as_ref()
                .is_some_and(|s| !s.derived.steps.iter().any(|step| step == "review"))
            {
                return Ok(
                    serde_json::json!({"ok":true,"reviewer":id,"state":"not-chosen","reasons":[]}),
                );
            }
            let base = signals
                .as_ref()
                .and_then(|s| s.base.clone())
                .map(Ok)
                .unwrap_or_else(|| adlc_packs::changes::base(dir).map_err(|e| e.to_string()))
                .map_err(failure)?;
            let listed = signals
                .as_ref()
                .map(|s| s.derived.reviewers.clone())
                .unwrap_or_else(adlc_review::reviewers::by_signal);
            let ids = signals.map_or_else(Vec::new, |s| s.signals.ids());
            // Preview builds Git objects with a temporary index so it uses the
            // same snapshot as review. The worktree and real index stay unchanged.
            let tree = adlc_review::snapshot::tree(top).map_err(failure)?;
            let mut choices =
                adlc_review::choose::choose(top, &base, &tree, &listed, &ids).map_err(&failure)?;
            if let Some(plan) = approved_plan(top, run, mode) {
                let paths = adlc_review::snapshot::paths(top, &base, &tree).map_err(&failure)?;
                adlc_review::choose::include_approved_tests(
                    top,
                    &base,
                    &tree,
                    &mut choices,
                    &paths,
                    &plan,
                )
                .map_err(failure)?;
            }
            if let Ok(Some(plan)) = covered_approved(top, run, mode) {
                let folder = crate::state::folder_in_dir(dir, run);
                let ignored =
                    adlc_review::choose::kept_behaviours_ignored(top, dir, &folder, &plan);
                adlc_review::choose::include_kept_behaviours(&plan, ignored, &mut choices);
            }
            adlc_review::choose::include_mutation_explanations(top, run, &mut choices);
            (choices, "would-run")
        }
    };
    let choice = choices.iter().find(|c| c.reviewer == id);
    Ok(
        serde_json::json!({"ok":true,"reviewer":id,"state":if choice.is_some() { selected } else { "not-chosen" },"reasons":choice.map_or(&[][..], |c| c.reasons.as_slice())}),
    )
}

/// Add the review's frozen paths that the list does not hold yet.
pub(crate) fn frozen_paths(folder: &str) -> Vec<String> {
    vec![
        ".adlc/config.json".into(),
        format!(".adlc/changes/{folder}/spec.md"),
        format!(".adlc/changes/{folder}/ticket.json"),
    ]
}

#[cfg(test)]
mod tests {
    use adlc_review::run::{ReviewResult, Status};

    fn result(id: &str, status: Status, error: Option<&str>) -> ReviewResult {
        ReviewResult {
            id: id.into(),
            model: "synthetic/model".into(),
            same_family: false,
            assumed_family: false,
            status,
            findings: vec![],
            error: error.map(Into::into),
            harness: false,
            removal_confirmations: vec![],
            pass_on_base_classes: vec![],
            preserved_behaviours: vec![],
            test_weakened: None,
        }
    }

    #[test]
    fn failure_message_names_failed_reviewers_without_error_text() {
        let results = [
            result("correctness", Status::Failed, None),
            result("tests", Status::Failed, Some("  ")),
            result("security", Status::Passed, None),
        ];
        assert_eq!(
            super::failed_reviewers(&results),
            "correctness: no error text was saved. tests: no error text was saved."
        );
    }

    #[test]
    fn review_refusal_next_is_the_concrete_action() {
        for (message, next) in [
            (
                "Verdict F1 has an empty checked path or command. Name each path read in review-verdicts.json, then call done.",
                "Name each path read in review-verdicts.json, then call done.",
            ),
            (
                "Reviewers failed: correctness: Timed out. Successful reviewers are saved. Call done to retry only failed reviewers.",
                "Call done to retry only failed reviewers.",
            ),
            (
                "Restore the run state and retry done.",
                "Restore the run state and retry done.",
            ),
        ] {
            assert_eq!(super::action(message), next);
        }
    }

    /// ADLC commits the pre-review answers that it took, and only those. A subject that
    /// the repository's pattern refuses, or an answer that `HEAD` already holds, commits nothing.
    #[test]
    fn the_core_commits_only_the_pre_review_answers_it_took() {
        use crate::testutil::git;
        // (name, the base's commit.subjectPattern, whether the answer is already committed,
        // whether ADLC commits)
        let cases = [
            ("no pattern", None, false, true),
            (
                "a pattern that takes the subject",
                Some("^chore"),
                false,
                true,
            ),
            (
                "a pattern that refuses the subject",
                Some("^feat"),
                false,
                false,
            ),
            ("an answer that HEAD holds", None, true, false),
        ];
        for (name, pattern, committed, commits) in cases {
            let top = crate::testutil::temp_repo("pre-review-answers-commit");
            let mut config = serde_json::json!({"signing":{"mode":"unsigned"}});
            if let Some(pattern) = pattern {
                config["commit"] = serde_json::json!({"subjectPattern": pattern});
            }
            std::fs::create_dir_all(top.join(".adlc")).unwrap();
            std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
            git(&top, &["add", "--", ".adlc/config.json"]).unwrap();
            git(&top, &["commit", "-q", "--no-gpg-sign", "-m", "base"]).unwrap();
            let base = git(&top, &["rev-parse", "HEAD"]).unwrap();
            let state_dir = crate::testutil::temp_dir("pre-review-answers-state");
            std::fs::write(state_dir.join("base"), base.trim()).unwrap();
            crate::review_findings::tests::write_state(&state_dir, "review", &[]);
            let file = state_dir.join("review.json");
            let mut state: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            state["staged"] = serde_json::json!(["correctness"]);
            std::fs::write(&file, state.to_string()).unwrap();
            let answer = ".adlc/changes/run-1/review-r1-correctness.json";
            let other = ".adlc/changes/run-1/review-r1-tests.json";
            for path in [answer, other] {
                std::fs::create_dir_all(top.join(path).parent().unwrap()).unwrap();
                std::fs::write(top.join(path), r#"{"findings":[],"complete":true}"#).unwrap();
            }
            if committed {
                git(&top, &["add", "--", answer]).unwrap();
                git(&top, &["commit", "-q", "--no-gpg-sign", "-m", "answer"]).unwrap();
            }
            let head = git(&top, &["rev-parse", "HEAD"]).unwrap();
            assert_eq!(
                super::commit_pre_review_answers(&top, &state_dir, "run-1"),
                commits,
                "{name}"
            );
            let status = git(&top, &["status", "--porcelain", "--untracked-files=all"]).unwrap();
            assert_eq!(
                status.contains("review-r1-correctness"),
                !commits && !committed,
                "{name}: {status}"
            );
            // A file that the pre-review did not give stays for the agent.
            assert!(status.contains("review-r1-tests"), "{name}: {status}");
            let moved = git(&top, &["rev-parse", "HEAD"]).unwrap() != head;
            assert_eq!(moved, commits, "{name}");
            if commits {
                let subject = git(&top, &["log", "-1", "--format=%s"]).unwrap();
                assert_eq!(subject.trim(), super::ANSWERS_SUBJECT, "{name}");
            }
        }
    }

    #[test]
    fn fold_answer_commits_folds_only_consecutive_unpushed_unstated_answer_commits() {
        use crate::testutil::{git, temp_dir, temp_repo};
        let commit_files = |top: &std::path::Path, subject: &str, files: &[(&str, &str)]| {
            for (path, text) in files {
                let target = top.join(path);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(target, text).unwrap();
            }
            git(top, &["add", "--all"]).unwrap();
            git(top, &["commit", "-q", "--no-gpg-sign", "-m", subject]).unwrap();
            git(top, &["rev-parse", "HEAD"]).unwrap().trim().to_owned()
        };
        let a1 = ".adlc/changes/T-1/review-r1-correctness.json";
        let a2 = ".adlc/changes/T-1/review-r1-security.json";
        let a3 = ".adlc/changes/T-1/review-verdicts.json";
        let s = super::ANSWERS_SUBJECT;
        type Entry<'a> = (&'a str, &'a [(&'a str, &'a str)]);
        struct Row<'a> {
            name: &'a str,
            commits: &'a [Entry<'a>],
            pushed_idx: Option<usize>,
            expect_folded: bool,
            expect_count: usize,
        }
        let rows = [
            Row {
                name: "three consecutive answer commits fold into one",
                commits: &[
                    (s, &[(a1, "{\"findings\":[]}")]),
                    (s, &[(a2, "{\"findings\":[]}")]),
                    (s, &[(a3, "{\"verdicts\":[]}")]),
                ],
                pushed_idx: None,
                expect_folded: true,
                expect_count: 1,
            },
            Row {
                name: "single answer commit stays unchanged",
                commits: &[(s, &[(a1, "{\"findings\":[]}")])],
                pushed_idx: None,
                expect_folded: false,
                expect_count: 1,
            },
            Row {
                name: "pushed answer commit stops folding",
                commits: &[
                    (s, &[(a1, "{\"findings\":[]}")]),
                    (s, &[(a2, "{\"findings\":[]}")]),
                    (s, &[(a3, "{\"verdicts\":[]}")]),
                ],
                pushed_idx: Some(0),
                expect_folded: true,
                expect_count: 2,
            },
            Row {
                name: "answer commit with code change is never folded",
                commits: &[
                    (s, &[(a1, "{\"findings\":[]}"), ("src/a.rs", "fn a() {}")]),
                    (s, &[(a2, "{\"findings\":[]}")]),
                ],
                pushed_idx: None,
                expect_folded: false,
                expect_count: 2,
            },
            Row {
                name: "answer commit after code commit folds only the answers above code",
                commits: &[
                    ("fix(core): fix bug", &[("src/a.rs", "fn a() {}")]),
                    (s, &[(a1, "{\"findings\":[]}")]),
                    (s, &[(a2, "{\"findings\":[]}")]),
                ],
                pushed_idx: None,
                expect_folded: true,
                expect_count: 2,
            },
        ];
        for Row {
            name,
            commits,
            pushed_idx,
            expect_folded,
            expect_count,
        } in rows
        {
            let top = temp_repo("fold-review-answers");
            git(&top, &["switch", "-q", "-c", "feature"]).unwrap();
            let base = commit_files(&top, "base", &[("README.md", "hi\n")]);
            let dir = temp_dir("fold-review-answers-dir");
            std::fs::write(dir.join("base"), &base).unwrap();
            let mut st: crate::state::RunState = serde_json::from_value(serde_json::json!({
                "run": "T-1", "request": "Synthetic", "session": "s-1", "branch": "feature",
                "open": 0, "status": "open", "flail": {}, "waiting_for": "agent",
                "questions": [], "answers": [],
            }))
            .unwrap();
            let mut ids = Vec::new();
            for (subject, files) in commits {
                ids.push(commit_files(&top, subject, files));
            }
            if let Some(idx) = pushed_idx {
                st.branch_pushed = Some(ids[idx].clone());
            }
            let tree_before = git(&top, &["rev-parse", "HEAD^{tree}"]).unwrap();
            assert_eq!(
                super::fold_answer_commits(&top, &dir, &st),
                expect_folded,
                "{name}"
            );
            assert_eq!(
                git(&top, &["rev-parse", "HEAD^{tree}"]).unwrap(),
                tree_before,
                "{name}: tree stays identical"
            );
            assert_eq!(
                git(&top, &["status", "--porcelain"]).unwrap(),
                "",
                "{name}: working tree stays clean"
            );
            let count: usize = git(&top, &["rev-list", "--count", &format!("{base}..HEAD")])
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert_eq!(count, expect_count, "{name}");
        }
    }
}
