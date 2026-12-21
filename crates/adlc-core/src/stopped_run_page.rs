//! Remove a stopped run's folder from chat: confirm kind `remove-stopped-run` (contract §7.2,
//! "Stopped-run folders").
//!
//! `start` refuses a branch whose diff holds the folder of a stopped run. The owner confirms on
//! the core's page, in a top-level chat, that the core removes exactly that folder in one commit.
//! The page binds the run, the worktree, the branch, HEAD and the folder's tree. The click acts
//! only while all of them are the same.
use crate::{git::Repo, refusal::Refusal, retroactive::local, state};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "remove-stopped-run";
pub(crate) const YES: &str = "Yes, remove this folder";
pub(crate) const NO: &str = "Keep the folder";
const BOUND: &str = "What the click does (checked again before it acts):";
const REASON: usize = 300;

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.run with the run id that the retroactive-stopped-run refusal names.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "confirmation-stale",
        "The stopped run, its folder, the branch or HEAD changed after the page was shown, so nothing was removed.",
        "Call start again. If it still refuses retroactive-stopped-run, request a new confirmation with kind remove-stopped-run.",
    )
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat can request or confirm the removal of a stopped run's folder, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

fn not_carried(run: &str, why: &str) -> Refusal {
    Refusal::new(
        "stopped-run-folder",
        format!("Run {run} is not a stopped run whose folder this branch holds: {why}."),
        "Call start again and pass the run id that its retroactive-stopped-run refusal names.",
    )
}

/// A checked request, in the canonical form that the page binds.
pub fn parse(params: &Value) -> Result<Value, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| key.as_str() != "run") {
        return Err(bad(format!(
            "params.{key} is not a field of a stopped-run removal."
        )));
    }
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A stopped-run removal needs a valid run id in params.run."))?;
    Ok(json!({"run": run}))
}

/// What the request shows and binds.
pub(crate) struct Prepared {
    pub detail: String,
    pub params: Value,
    pub snapshot: String,
}

fn digest(params: &Value) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(params).expect("params serialize"))
}

/// The facts that the page binds: the stopped run, this worktree, its branch, HEAD, and the
/// folder's tree and file count at HEAD.
fn facts(repo: &Repo, run: &str) -> Result<Value, Refusal> {
    let st = state::load(&repo.common_dir, run)
        .map_err(|_| not_carried(run, "this repository has no readable run with that id"))?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != state::RunStatus::Stopped {
        return Err(not_carried(run, "the run is not stopped"));
    }
    let branch = repo.branch.as_deref().ok_or_else(|| {
        Refusal::new(
            "detached-head",
            "HEAD is detached, so no branch holds the folder.",
            "Check out the run's branch, then call start again.",
        )
    })?;
    let head = local::read(&repo.top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let bases = local::merge_bases(&repo.top, &head)?;
    let [base] = bases.as_slice() else {
        return Err(not_carried(
            run,
            "the branch has no single merge-base with origin's default branch",
        ));
    };
    if !crate::restart::carried_runs(repo, base, &head)?
        .iter()
        .any(|id| id == run)
    {
        return Err(not_carried(
            run,
            "no commit since the merge-base adds or changes its ticket",
        ));
    }
    let folder = format!(
        ".adlc/changes/{}",
        crate::state::folder_of(&repo.common_dir, run)
    );
    let entry = local::read(&repo.top, &["ls-tree", "-z", "HEAD", "--", &folder])?;
    let tree = entry
        .strip_prefix("040000 tree ")
        .and_then(|rest| rest.strip_suffix(&format!("\t{folder}\0")))
        .filter(|oid| adlc_evidence::object_id(oid))
        .ok_or_else(|| not_carried(run, "HEAD holds no such folder"))?
        .to_owned();
    let files = local::read(
        &repo.top,
        &["ls-tree", "-r", "-z", "--name-only", "HEAD", "--", &folder],
    )?
    .split('\0')
    .filter(|path| !path.is_empty())
    .count();
    // Only the committed folder goes: a change in it would be lost or left behind.
    crate::statements::require_clean_under(
        repo,
        "start",
        &folder,
        "Ask the owner to commit or restore the changes in the stopped run's folder, then request the confirmation again.",
    )?;
    Ok(json!({
        "run": run,
        "folder": folder,
        "worktree": repo.top.to_string_lossy(),
        "branch": branch,
        "head": head,
        "tree": tree,
        "files": files,
    }))
}

/// A leader acts in its child's branch worktree. Other requests keep their own checkout.
fn checkout(repo: &Repo, run: &str, session: &str) -> Result<(Repo, Option<String>), Refusal> {
    let st = state::load(&repo.common_dir, run)
        .map_err(|_| not_carried(run, "this repository has no readable run with that id"))?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != state::RunStatus::Stopped {
        return Err(not_carried(run, "the run is not stopped"));
    }
    let leader = if st.session == session {
        false
    } else {
        let ancestors = state::checked_ancestors(&st.session, &mut |id| {
            state::ancestor_links(&repo.common_dir, id)
        })
        .map_err(|_| session_refusal())?;
        ancestors.iter().any(|ancestor| ancestor == session)
    };
    if leader {
        let target = crate::remote_run::worktree(repo, &st)?.ok_or_else(|| {
            Refusal::new(
                "remote-worktree-missing",
                format!("No worktree has the branch of stopped run {run} checked out."),
                "Check out the run's branch in a worktree, then request the confirmation again.",
            )
        })?;
        Ok((target, Some(st.session)))
    } else {
        Ok((repo.clone(), None))
    }
}

/// Checks a request and builds its page. Nothing changes.
pub(crate) fn request(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
) -> Result<Prepared, Refusal> {
    let parsed = parse(params)?;
    if !crate::remote_run::top_level(repo, session) {
        return Err(session_refusal());
    }
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    let run = parsed["run"].as_str().unwrap_or_default();
    let (target, holder) = checkout(repo, run, session)?;
    let mut bound = facts(&target, run)?;
    if let Some(holder) = holder {
        bound["holder"] = json!(holder);
    }
    let cut: String = reason.chars().take(REASON).collect();
    let mut shown_reason = crate::remote_run::one_line(&cut);
    if reason.chars().count() > REASON {
        shown_reason.push('…');
    }
    let run = bound["run"].as_str().unwrap_or_default();
    let folder = bound["folder"].as_str().unwrap_or_default();
    let detail = format!(
        "{BOUND}\nRemove the folder `{folder}/` of stopped run {run} in one commit, `chore: remove stopped run {run}`. Nothing else changes.\nWorktree: {}\nBranch: {}\nHEAD: {}\nFiles in the folder: {}\nThe run's state and commits stay. Then the agent calls start again, and the new run checks every commit since the merge-base.\n\nAgent's reason (unverified): {shown_reason}",
        crate::remote_run::one_line(bound["worktree"].as_str().unwrap_or_default()),
        crate::remote_run::one_line(bound["branch"].as_str().unwrap_or_default()),
        bound["head"].as_str().unwrap_or_default(),
        bound["files"],
    );
    Ok(Prepared {
        detail,
        snapshot: digest(&bound),
        params: bound,
    })
}

/// Removes the folder of a clicked, current page in one commit, once. The confirmation record
/// is already removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    crate::confirm::away_off()?;
    if !crate::remote_run::allowed(repo, pending, answerer) {
        return Err(session_refusal());
    }
    crate::confirm::check_generation(repo, pending)?;
    let params = &pending["params"];
    if pending["snapshot"].as_str() != Some(digest(params).as_str()) {
        return Err(stale());
    }
    let run = parse(&json!({"run": params["run"]})).map_err(|_| stale())?["run"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    // The stopped run's lock keeps another removal or a resume of that run out.
    let _lock = state::lock(&state::run_dir(&repo.common_dir, &run))?;
    let (target, holder) = checkout(repo, &run, answerer).map_err(|_| stale())?;
    let mut current = facts(&target, &run).map_err(|_| stale())?;
    if let Some(holder) = holder {
        current["holder"] = json!(holder);
    }
    if current != *params {
        return Err(stale());
    }
    let folder = params["folder"].as_str().unwrap_or_default();
    let message = format!("chore: remove stopped run {run}");
    let failure = |verb: &str, error: &str| {
        Refusal::new(
            "stopped-run-remove",
            format!("Cannot {verb} the removal of `{folder}/`: {error}."),
            format!(
                "In worktree `{}`, check `git status -- {folder}`. Restore the folder with `git restore --staged --worktree -- {folder}`, or commit its removal with `git commit -m \"{message}\" -- {folder}`, then call start again.",
                crate::remote_run::one_line(&target.top.display().to_string()),
            ),
        )
    };
    for (verb, args) in [
        ("stage", vec!["rm", "-r", "-q", "--", folder]),
        (
            "commit",
            vec!["commit", "--no-verify", "-q", "-m", &message, "--", folder],
        ),
    ] {
        let mut command = adlc_evidence::git_checkout_command(&target.top)
            .map_err(|e| failure(verb, &e.message))?;
        command.args(["-c", "core.fsmonitor=false", "--literal-pathspecs"]);
        command.args(&args);
        let _refs = adlc_evidence::git_runs(&command);
        let output = command
            .output()
            .map_err(|e| failure(verb, &e.to_string()))?;
        if !output.status.success() {
            return Err(failure(
                verb,
                String::from_utf8_lossy(&output.stderr).trim(),
            ));
        }
    }
    let commit = local::read(&target.top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    Ok(json!({
        "ok": true,
        "kind": KIND,
        "stoppedRun": run,
        "commit": commit,
        "text": format!(
            "The core removed `{folder}/` of stopped run {run} in commit {commit} (`{message}`). Call start again with the same request, or none."
        ),
    }))
}
