//! Moves a retroactive run before approval onto the newest commit of origin's default branch
//! (contract 7.2, "Move a run onto a newer base: `rebase`", retroactive mode).
//!
//! The core replays every commit since the recorded merge-base `B` in a worktree of its own,
//! with trusted git. The newer base must leave the branch's paths alone, so the replay keeps
//! the patch id and the signals that the diff raised. Every check runs before the branch moves.

use super::local;
use crate::{
    git::Repo,
    rebase::{
        RETROACTIVE_RESTART_NEXT, changed_paths, changed_rules, commit_of, fetch, lost_plan_paths,
        short, trusted,
    },
    refusal::Refusal,
    state::{self, Rebase, RunState, WaitingFor},
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn refuse(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn read(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let out = trusted(top, args, false)?;
    if !out.status.success() {
        return Err(refuse(
            "rebase-read",
            format!(
                "git {} failed: {}",
                args[0],
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Check the local git objects and fetch missing history, then call rebase again.",
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A worktree that the replay owns. Dropping it removes the worktree and its files.
struct Scratch<'a> {
    top: &'a Path,
    path: PathBuf,
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        let path = self.path.to_string_lossy();
        let _ = trusted(self.top, &["worktree", "remove", "--force", &path], true);
        let _ = std::fs::remove_dir_all(&self.path);
        let _ = trusted(self.top, &["worktree", "prune"], true);
    }
}

/// Replays `commits` on `to` and returns each commit's replay, in order.
fn replay(
    repo: &Repo,
    run: &str,
    to: &str,
    commits: &[String],
) -> Result<Vec<(String, String)>, Refusal> {
    let signed = crate::base_move::signs(&repo.top, commits)?;
    let path = repo.common_dir.join("adlc-next/rebase").join(run);
    let _ = std::fs::remove_dir_all(&path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| crate::engine::state_io(parent, &e))?;
    }
    let text = path.to_string_lossy().into_owned();
    let added = trusted(
        &repo.top,
        &["worktree", "add", "--quiet", "--detach", &text, to],
        true,
    )?;
    if !added.status.success() {
        return Err(crate::rebase::git_failure(
            "rebase-move",
            "worktree add",
            &added.stderr,
            "Check git worktree list, then call rebase again.",
        ));
    }
    let scratch = Scratch {
        top: &repo.top,
        path,
    };
    let sign = if signed { "-S" } else { "--no-gpg-sign" };
    let mut replayed = Vec::new();
    for commit in commits {
        let out = trusted(
            &scratch.path,
            &[
                "-c",
                "rerere.enabled=false",
                "cherry-pick",
                "--allow-empty",
                "--allow-empty-message",
                "--no-rerere-autoupdate",
                sign,
                commit,
            ],
            true,
        )?;
        if !out.status.success() {
            let _ = trusted(&scratch.path, &["cherry-pick", "--abort"], true);
            let detail = format!(
                "{} {}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
            return Err(if signed && detail.contains("sign") {
                refuse(
                    "rebase-signing",
                    format!(
                        "The replay of commit {} failed to sign: {}",
                        short(commit),
                        detail.trim()
                    ),
                    "Fix your git signing setup so that `git commit -S` works, then call rebase again. The core never replays signed work unsigned.",
                )
            } else {
                refuse(
                    "rebase-conflict",
                    format!(
                        "The replay of commit {} on the newer base failed: {}",
                        short(commit),
                        detail.trim()
                    ),
                    RETROACTIVE_RESTART_NEXT,
                )
            });
        }
        replayed.push((commit.clone(), read(&scratch.path, &["rev-parse", "HEAD"])?));
    }
    Ok(replayed)
}

/// The recorded commit list of the ticket: up to 50 `{sha, subject}` entries of `base..head`.
fn commit_list(top: &Path, base: &str, head: &str) -> Result<Vec<Value>, Refusal> {
    let hashes = read(top, &["rev-list", "--reverse", &format!("{base}..{head}")])?;
    let mut recorded = Vec::new();
    for sha in hashes.lines().take(50) {
        let subject = read(top, &["show", "-s", "--format=%s", sha])?;
        let subject = adlc_evidence::scrub(&subject, &[])
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect::<String>();
        recorded.push(json!({"sha":sha,"subject":subject}));
    }
    Ok(recorded)
}

/// Moves a retroactive run at a planning step. The caller checked the session, the step,
/// the branch and that the chain holds no signed decision.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rebase(
    repo: &Repo,
    dir: &Path,
    st: &mut RunState,
    request: &Value,
    table: &crate::steps::StepTable,
    mode: Option<&crate::eval::EvalMode>,
    step: &str,
    branch: &str,
) -> Result<Value, Refusal> {
    let work = st.retroactive.clone().unwrap_or_default();
    let (Some(from), Some(old_head), Some(patch_id)) = (
        work["base"].as_str().map(str::to_owned),
        work["head"].as_str().map(str::to_owned),
        work["patchId"].as_str().map(str::to_owned),
    ) else {
        return Err(refuse(
            "retroactive-moved",
            "The run's recorded base, head or patch id is missing.",
            RETROACTIVE_RESTART_NEXT,
        ));
    };
    local::check_moved(repo, st)?;
    let signals = crate::signals::checked(&repo.top, dir, st)?;
    let default = match &signals.base_ref {
        Some(base_ref) if crate::publication::has_origin(repo)? => {
            crate::signals::default_branch(&repo.top, base_ref)?
        }
        _ => None,
    };
    let Some((tracking, remote)) = default else {
        return Err(refuse(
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
    let head = crate::statements::head(repo)?;
    let to = fetch(repo, &tracking, &remote)?;
    let mut reply = json!({"ok": true, "run": st.run, "step": step, "from": from, "to": to});
    let current = trusted(
        &repo.top,
        &["merge-base", "--is-ancestor", &to, &head],
        false,
    )?;
    if to == from || current.status.success() {
        reply["moved"] = json!(false);
        reply["text"] = json!(format!(
            "The branch already holds {}, the tip of {tracking}. Nothing moved. Call next.",
            short(&to)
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
        return Err(refuse(
            "rebase-not-forward",
            format!(
                "The tip {} of {tracking} does not contain the recorded merge-base {}.",
                short(&to),
                short(&from)
            ),
            RETROACTIVE_RESTART_NEXT,
        ));
    }
    let merges = read(
        &repo.top,
        &["rev-list", "--merges", &format!("{from}..{head}")],
    )?;
    if !merges.is_empty() {
        return Err(refuse(
            "rebase-merge-commits",
            format!(
                "The branch holds merge commits since the merge-base {}, such as {}. The core replays only a linear history.",
                short(&from),
                short(merges.lines().next().unwrap_or_default())
            ),
            RETROACTIVE_RESTART_NEXT,
        ));
    }
    let changed = changed_paths(&repo.top, &from, &to)?;
    let rules = changed_rules(&changed, st.folder());
    if !rules.is_empty() {
        let listed: Vec<&str> = rules.iter().map(String::as_str).collect();
        return Err(refuse(
            "rebase-rules-changed",
            format!(
                "The newer base changes the run's rules or config: {}. The run's signals and steps come from its base.",
                crate::statements::list_paths(&listed)
            ),
            RETROACTIVE_RESTART_NEXT,
        ));
    }
    let own = changed_paths(&repo.top, &from, &head)?;
    let overlap: Vec<&str> = changed
        .iter()
        .map(|(_, path)| path.as_str())
        .filter(|path| own.iter().any(|(_, mine)| mine == path))
        .collect();
    if !overlap.is_empty() {
        return Err(refuse(
            "rebase-overlap",
            format!(
                "The newer base also changes paths that the branch changes: {}. The core moves only work that the newer base leaves alone.",
                crate::statements::list_paths(&overlap)
            ),
            RETROACTIVE_RESTART_NEXT,
        ));
    }
    let (mut signals, steps_changed) =
        crate::signals::rederive_at(&repo.top, dir, st, table, mode, &from, &to)?;
    let lost = lost_plan_paths(&repo.top, st.folder(), &to, &changed)?;
    if !lost.is_empty() {
        let listed: Vec<&str> = lost.iter().map(String::as_str).collect();
        return Err(refuse(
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

    let commits: Vec<String> = read(
        &repo.top,
        &["rev-list", "--reverse", &format!("{from}..{head}")],
    )?
    .lines()
    .map(str::to_owned)
    .collect();
    let replayed = replay(repo, &st.run, &to, &commits)?;
    let new_head = replayed
        .iter()
        .find(|(old, _)| *old == old_head)
        .map(|(_, new)| new.clone())
        .ok_or_else(|| {
            refuse(
                "retroactive-moved",
                format!(
                    "The recorded head {} is not among the replayed commits.",
                    short(&old_head)
                ),
                RETROACTIVE_RESTART_NEXT,
            )
        })?;
    let tip = replayed.last().map_or(to.clone(), |(_, new)| new.clone());
    let digest = adlc_evidence::subject(
        &repo.top,
        &new_head,
        Some(adlc_evidence::Change {
            base: &to,
            run: "retroactive",
        }),
    )
    .map_err(|e| refuse("rebase-read", e.message, e.next))?;
    if digest.patch_id.as_deref() != Some(patch_id.as_str()) {
        return Err(refuse(
            "rebase-changed-work",
            "On the newer base the commits have another patch id, so the replay changed the work.",
            RETROACTIVE_RESTART_NEXT,
        ));
    }

    // `--keep` moves the branch and keeps the run folder's uncommitted plan files.
    let moved = trusted(&repo.top, &["reset", "--quiet", "--keep", &tip], true)?;
    if !moved.status.success() {
        return Err(crate::rebase::git_failure(
            "rebase-move",
            "reset --keep",
            &moved.stderr,
            "Check git status and the files that git names, then call rebase again.",
        ));
    }
    let undo = |refusal: Refusal| {
        // Return the branch to the old commits, so the run state and HEAD agree again.
        let _ = trusted(&repo.top, &["reset", "--quiet", "--keep", &head], true);
        refusal
    };
    if commit_of(&repo.top, "HEAD").map_err(undo)?.as_deref() != Some(tip.as_str()) {
        return Err(undo(refuse(
            "rebase-move",
            format!("HEAD did not move to {}.", short(&tip)),
            "Check git status, then call rebase again.",
        )));
    }
    let recorded = commit_list(&repo.top, &to, &new_head).map_err(undo)?;
    {
        let work = st.retroactive.as_mut().expect("retroactive mode");
        work["base"] = json!(to);
        work["head"] = json!(new_head);
        work["tree"] = json!(digest.git_tree);
        work["commits"] = json!(recorded);
    }
    crate::signals::move_retroactive_base(&repo.top, dir, st, &to, &new_head, &mut signals)
        .map_err(undo)?;
    super::planning_read::reread_owner(repo, st);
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
        step: step.to_owned(),
        at,
        by: None,
    });
    reply["moved"] = json!(true);
    reply["head"] = json!(new_head);
    reply["stepsChanged"] = json!(steps_changed);
    reply["steps"] = json!(signals.derived.steps);
    reply["signals"] = json!(signals.signals.ids());
    reply["text"] = json!(format!(
        "The core replayed the {} commits of run {} on branch {branch} from merge-base {} onto {}, the tip of {tracking}. The patch id stays the same. {}Call next.",
        commits.len(),
        st.run,
        short(&from),
        short(&to),
        if approval_dropped {
            "The plan approval will be asked again. "
        } else {
            ""
        }
    ));
    state::append_log(
        dir,
        &json!({"ts": at, "event": "rebase", "from": from, "to": to, "step": step,
                "head": new_head, "stepsChanged": steps_changed,
                "steps": signals.derived.steps, "signals": signals.signals.ids()}),
    )
    .map_err(|e| crate::engine::state_io(dir, &e))?;
    crate::engine::persist(dir, st, request, &reply, None)?;
    Ok(reply)
}
