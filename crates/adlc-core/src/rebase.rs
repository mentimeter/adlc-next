//! Moves an open run with no commits past its base onto the newest commit of origin's
//! default branch (contract 7.2, "Move a run onto a newer base: `rebase`").
//!
//! The core fetches and moves the branch itself, with trusted git. The agent never runs
//! a fetch or a rebase. Every check runs before the first write, and each one refuses.

use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, Rebase, RunState, RunStatus, WaitingFor},
};
use serde_json::{Value, json};
use std::path::Path;

/// The open steps at which a run can move. A later step needs a plan commit, so its run
/// always has a commit past its base.
pub const STEPS: [&str; 3] = ["plan", "questions", "plan-approval"];

pub(crate) const RESTART_NEXT: &str = "Ask the owner to stop this run with the `confirm` action, kind `stop`, then call start <request> for a new run on the current default branch.";

/// The restart route of a retroactive run. A new run on the default branch would leave the
/// branch's commits behind, so the owner keeps the work commits on the branch and starts a
/// new run there.
pub(crate) const RETROACTIVE_RESTART_NEXT: &str = "Ask the owner to stop this run with the `confirm` action, kind `stop`. Then remove the run's `.adlc` files from the branch so it holds only the work commits, rebase the branch onto the current default branch, and call start <request> for a new run on that branch with the same request.";

/// The restart route for the run's mode: a retroactive run keeps its commits on the branch.
pub(crate) fn restart_next(st: &RunState) -> &'static str {
    if st.retroactive.is_some() {
        RETROACTIVE_RESTART_NEXT
    } else {
        RESTART_NEXT
    }
}

pub(crate) fn short(oid: &str) -> &str {
    &oid[..oid.len().min(12)]
}

pub(crate) fn git_failure(code: &'static str, what: &str, stderr: &[u8], next: &str) -> Refusal {
    Refusal::new(
        code,
        format!(
            "git {what} failed: {}",
            String::from_utf8_lossy(stderr).trim()
        ),
        next,
    )
}

pub(crate) fn trusted(
    top: &Path,
    args: &[&str],
    write: bool,
) -> Result<std::process::Output, Refusal> {
    // The only write is `reset --keep`, which writes files: clone filter drivers stay off.
    let command = if write {
        adlc_evidence::git_checkout_command(top)
    } else {
        adlc_evidence::git_read_command(top)
    };
    let mut command = command.map_err(|e| Refusal::new("trusted-git", e.message, e.next))?;
    command.args(args);
    adlc_evidence::git_output(&mut command, &[]).map_err(|e| {
        Refusal::new(
            "trusted-git",
            format!("Cannot run git {}: {e}.", args[0]),
            "Check that git runs from the trusted PATH, then call rebase again.",
        )
    })
}

pub(crate) fn commit_of(top: &Path, reference: &str) -> Result<Option<String>, Refusal> {
    let out = trusted(
        top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
        false,
    )?;
    Ok(out
        .status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|oid| !oid.is_empty()))
}

/// The paths that differ between two commits, with git's status letter.
pub(crate) fn changed_paths(
    top: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<(char, String)>, Refusal> {
    let out = trusted(
        top,
        &[
            "diff",
            "--name-status",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            from,
            to,
            "--",
        ],
        false,
    )?;
    if !out.status.success() {
        return Err(git_failure(
            "rebase-read",
            "diff",
            &out.stderr,
            "Check that both commits are in the repository, then call rebase again.",
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fields = text.split('\0').filter(|field| !field.is_empty());
    let mut paths = Vec::new();
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        paths.push((status.chars().next().unwrap_or('M'), path.to_owned()));
    }
    Ok(paths)
}

/// Paths under a `.adlc` folder that differ between the two bases. The root config is not
/// listed: [`crate::signals::rederive_at`] derives the run's signals and steps from it again.
/// The run folders of other runs are not listed either.
pub(crate) fn changed_rules(changed: &[(char, String)], folder: &str) -> Vec<String> {
    let own = format!(".adlc/changes/{folder}/");
    changed
        .iter()
        .map(|(_, path)| path)
        .filter(|path| path.split('/').any(|part| part == ".adlc"))
        .filter(|path| path.as_str() != ".adlc/config.json")
        .filter(|path| !path.starts_with(".adlc/changes/") || path.starts_with(&own))
        .filter(|path| !adlc_signals::living_spec(path))
        .cloned()
        .collect()
}

/// Words of the plan files that name a path the old base has and the new base lost: a
/// `scope` entry of `ticket.json`, or a word in backticks in `spec.md` or `questions.json`.
pub(crate) fn lost_plan_paths(
    top: &Path,
    folder: &str,
    to: &str,
    changed: &[(char, String)],
) -> Result<Vec<String>, Refusal> {
    let deleted: Vec<&str> = changed
        .iter()
        .filter(|(status, _)| *status == 'D')
        .map(|(_, path)| path.as_str())
        .collect();
    if deleted.is_empty() {
        return Ok(vec![]);
    }
    let folder = top.join(".adlc/changes").join(folder);
    let mut words: Vec<String> = Vec::new();
    if let Ok(bytes) = std::fs::read(folder.join("ticket.json"))
        && let Ok(ticket) = serde_json::from_slice::<Value>(&bytes)
    {
        words.extend(
            ticket["scope"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    for name in ["spec.md", "questions.json"] {
        let text = adlc_evidence::run_data::read_run_file(&folder, name)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        for (index, quoted) in text.split('`').enumerate() {
            if index % 2 == 1 {
                words.extend(quoted.split_whitespace().map(str::to_owned));
            }
        }
    }
    let mut lost = Vec::new();
    for word in words {
        let path = word
            .trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ':' | '(' | ')'))
            .trim_start_matches("./")
            .trim_end_matches('/');
        if path.is_empty() || lost.iter().any(|seen| seen == path) {
            continue;
        }
        let gone = deleted.contains(&path)
            || (deleted.iter().any(|file| {
                file.strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/'))
            }) && !trusted(top, &["cat-file", "-e", &format!("{to}:{path}")], false)?
                .status
                .success());
        if gone {
            lost.push(path.to_owned());
        }
    }
    Ok(lost)
}

/// Checks that the run can move, fetches origin's default branch and moves the run onto it.
/// On success the caller's state holds the new base; this function saves it and logs it.
pub(crate) fn rebase(
    repo: &Repo,
    dir: &Path,
    st: &mut RunState,
    session: &str,
    request: &Value,
    table: &crate::steps::StepTable,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Value, Refusal> {
    if st.status != RunStatus::Open {
        return Err(Refusal::new(
            "run-closed",
            format!("Run {} is no longer open.", st.run),
            "Call start <request> to begin a new run.",
        ));
    }
    if st.session != session && !st.sessions.contains(session) {
        return Err(Refusal::new(
            "rebase-not-holder",
            format!("This session does not hold run {}.", st.run),
            "Call rebase from the session that holds the run.",
        ));
    }
    let step = state::step_id(dir, st.open).unwrap_or_default();
    // An approved run with committed work moves only with the owner (contract 7.1, "Move an
    // approved run onto a newer base"). The checks run here, so the agent learns early.
    if crate::base_move::STEPS.contains(&step.as_str()) {
        return Err(crate::base_move::agent_rebase(repo, dir, st));
    }
    if !STEPS.contains(&step.as_str()) {
        return Err(Refusal::new(
            "rebase-too-late",
            format!(
                "Run {} is at step `{step}`. Only a run at plan, questions or plan-approval can move onto a newer base.",
                st.run
            ),
            restart_next(st),
        ));
    }
    let Some(branch) = st
        .branch
        .clone()
        .filter(|b| repo.branch.as_deref() == Some(b))
    else {
        return Err(Refusal::new(
            "rebase-branch",
            "This checkout is not on the run's branch.",
            match &st.branch {
                Some(branch) => format!("Call rebase from the checkout of branch `{branch}`."),
                None => restart_next(st).to_owned(),
            },
        ));
    };
    // The chain is append-only. A signed statement for the old base cannot be taken back.
    let entries = adlc_evidence::checked_chain(&repo.top, &st.run)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
    for (_, bytes) in &entries {
        let statement: adlc_evidence::Statement = serde_json::from_slice(bytes).map_err(|e| {
            Refusal::new(
                "evidence",
                format!("Cannot read a statement of the run's chain: {e}."),
                restart_next(st),
            )
        })?;
        if !matches!(
            statement.predicate.result,
            adlc_evidence::StepResult::NotRun { .. }
        ) {
            return Err(Refusal::new(
                "rebase-approved",
                format!(
                    "The run's chain already holds a signed `{}` statement. A signed statement cannot move to a different base.",
                    statement.predicate.step
                ),
                restart_next(st),
            ));
        }
    }
    if st.retroactive.is_some() {
        return crate::retroactive::rebase::rebase(
            repo, dir, st, request, table, mode, &step, &branch,
        );
    }
    let signals = crate::signals::checked(&repo.top, dir, st)?;
    let file = adlc_packs::changes::base(dir)
        .map_err(|e| Refusal::new("signals-state", e.message, e.next))?;
    let head = crate::statements::head(repo)?;
    let from = match (&signals.base, &signals.start_head) {
        (Some(base), Some(start)) if *base == head && *start == head && file == head => head,
        _ => {
            return Err(Refusal::new(
                "rebase-has-commits",
                format!(
                    "HEAD {} is not the run base {}. Only a run with no commits past its base can move.",
                    short(&head),
                    short(signals.base.as_deref().unwrap_or("(none)")),
                ),
                RESTART_NEXT,
            ));
        }
    };
    let default = match &signals.base_ref {
        Some(base_ref) if crate::publication::has_origin(repo)? => {
            crate::signals::default_branch(&repo.top, base_ref)?
        }
        _ => None,
    };
    let Some((tracking, remote)) = default else {
        return Err(Refusal::new(
            "rebase-no-default",
            "The run base does not come from origin's default branch, so there is no newer base to move onto.",
            "Call next to continue the run on its base.",
        ));
    };
    let folder = format!(".adlc/changes/{}", st.folder());
    crate::statements::require_clean_outside(
        repo,
        "rebase",
        &folder,
        &format!(
            "Ask the owner to remove or set aside the listed changes outside {folder}/, then call rebase again."
        ),
    )?;

    let to = fetch(repo, &tracking, &remote)?;
    let mut reply = json!({"ok": true, "run": st.run, "step": step, "from": from, "to": to});
    if to == from {
        reply["moved"] = json!(false);
        reply["text"] = json!(format!(
            "The run base {} is already the tip of {tracking}. Nothing moved. Call next.",
            short(&from)
        ));
        crate::engine::persist(dir, st, request, &reply, None)?;
        return Ok(reply);
    }
    let forward = trusted(
        &repo.top,
        &["merge-base", "--is-ancestor", &from, &to],
        false,
    )?;
    if !forward.status.success() {
        return Err(Refusal::new(
            "rebase-not-forward",
            format!(
                "The tip {} of {tracking} does not contain the run base {}.",
                short(&to),
                short(&from)
            ),
            RESTART_NEXT,
        ));
    }
    let changed = changed_paths(&repo.top, &from, &to)?;
    let rules = changed_rules(&changed, st.folder());
    if !rules.is_empty() {
        let listed: Vec<&str> = rules.iter().map(String::as_str).collect();
        return Err(Refusal::new(
            "rebase-rules-changed",
            format!(
                "The newer base changes the run's rules or config: {}. The run's signals and steps come from its base.",
                crate::statements::list_paths(&listed)
            ),
            RESTART_NEXT,
        ));
    }
    let (signals, steps_changed) =
        crate::signals::rederive_at(&repo.top, dir, st, table, mode, &from, &to)?;
    let lost = lost_plan_paths(&repo.top, st.folder(), &to, &changed)?;
    if !lost.is_empty() {
        let listed: Vec<&str> = lost.iter().map(String::as_str).collect();
        return Err(Refusal::new(
            "rebase-plan-paths",
            format!(
                "The plan files name paths that the newer base {} no longer has: {}.",
                short(&to),
                crate::statements::list_paths(&listed)
            ),
            format!(
                "Dispatch the planner to check the plan against the newer base and to drop or replace those paths. It can read the newer base with `git show {tracking}:<path>` and `git log {from}..{tracking} -- <path>`. Then call rebase again."
            ),
        ));
    }

    // `--keep` moves the branch and keeps the run folder's uncommitted plan files.
    let moved = trusted(&repo.top, &["reset", "--quiet", "--keep", &to], true)?;
    if !moved.status.success() {
        return Err(git_failure(
            "rebase-move",
            "reset --keep",
            &moved.stderr,
            "Check git status and the files that git names, then call rebase again.",
        ));
    }
    let undo = |refusal: Refusal| {
        // Return the branch to the old base, so the run state and HEAD agree again.
        let _ = trusted(&repo.top, &["reset", "--quiet", "--keep", &from], true);
        refusal
    };
    if crate::statements::head(repo).map_err(undo)? != to {
        return Err(undo(Refusal::new(
            "rebase-move",
            format!("HEAD did not move to {}.", short(&to)),
            "Check git status, then call rebase again.",
        )));
    }
    crate::signals::move_base(&repo.top, dir, st, &to, &signals).map_err(undo)?;
    let before = st.questions.len();
    st.questions.retain(|q| !q.id.starts_with("approval-"));
    let approval_dropped = st.questions.len() != before || st.team_review_skip.is_some();
    st.team_review_skip = None;
    if st.questions.is_empty() {
        st.waiting_for = WaitingFor::Agent;
    }
    let at = crate::engine::now_millis();
    st.rebases.push(Rebase {
        from: from.clone(),
        to: to.clone(),
        step: step.clone(),
        at,
        by: None,
    });
    reply["moved"] = json!(true);
    reply["stepsChanged"] = json!(steps_changed);
    reply["steps"] = json!(signals.derived.steps);
    reply["signals"] = json!(signals.signals.ids());
    reply["text"] = json!(format!(
        "The core moved run {} on branch {branch} from {} onto {}, the tip of {tracking}. {}{}Call next.",
        st.run,
        short(&from),
        short(&to),
        if steps_changed {
            format!(
                "On the newer base the run's signals are {} and its steps are {}. ",
                signals.signals.ids().join(", "),
                signals.derived.steps.join(", ")
            )
        } else {
            String::new()
        },
        if approval_dropped {
            "The plan approval will be asked again. "
        } else {
            ""
        }
    ));
    state::append_log(
        dir,
        &json!({"ts": at, "event": "rebase", "from": from, "to": to, "step": step,
                "stepsChanged": steps_changed, "steps": signals.derived.steps,
                "signals": signals.signals.ids()}),
    )
    .map_err(|e| crate::engine::state_io(dir, &e))?;
    crate::engine::persist(dir, st, request, &reply, None)?;
    Ok(reply)
}

/// Fetches origin's default branch into its tracking ref and returns the new tip.
pub(crate) fn fetch(repo: &Repo, tracking: &str, remote: &str) -> Result<String, Refusal> {
    // One refspec into the tracking ref, no tags and no submodules. The fetch never forces the
    // tracking ref, so a rewritten default branch fails here.
    let refspec = format!("{remote}:{tracking}");
    let fetched = trusted(
        &repo.top,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "origin",
            &refspec,
        ],
        true,
    )?;
    if !fetched.status.success() {
        return Err(git_failure(
            "rebase-fetch",
            "fetch",
            &fetched.stderr,
            "Check the network and origin's default branch, then call rebase again.",
        ));
    }
    commit_of(&repo.top, tracking)?.ok_or_else(|| {
        Refusal::new(
            "rebase-fetch",
            format!("{tracking} names no commit after the fetch."),
            "Check origin's default branch, then call rebase again.",
        )
    })
}
