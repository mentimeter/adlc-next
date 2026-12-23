//! A feedback round from chat: the owner reopens a finished run on the core's confirmation
//! page (contract 7.2, "Feedback rounds from chat").
//!
//! Only the page confirms. The page binds the requesting chat, the run, the pull request
//! head, the round and the picked items with their text. The click reads the pull request
//! again, checks every bound value before any write and again under the run lock, and then
//! reopens once through the path of a terminal reopen.
use crate::{
    confirm::state_digest,
    git::Repo,
    refusal::Refusal,
    remote_run::{Prepared, one_line, top_level},
    reopen::{self, Source},
    state::{self, RunState},
};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "reopen";
const YES: &str = "Yes, reopen this run";
const NO: &str = "Keep the run finished";
const BOUND: &str = "What the click does (checked again before it acts):";
/// The fields that a request may hold.
const PARAMS: [&str; 3] = ["run", "items", "commonDir"];
/// The fields that the saved confirmation holds. The core writes them, never the agent.
const SAVED: [&str; 5] = ["run", "items", "commit", "round", "pullRequest"];
/// The characters of an item's first line that the page shows.
const FIRST_LINE: usize = 120;
/// The characters of the agent's reason that the page shows.
const REASON: usize = 300;
/// The characters of other text from GitHub or the agent that the page shows on one line.
const FIELD: usize = 200;

/// Shows `text` on one line, cut at `limit` characters before escaping.
fn shown(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    let cut: String = text.chars().take(limit).collect();
    let mut line = one_line(&cut);
    if count > limit {
        line.push('…');
    }
    line
}

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.run with a finished run id from `adlc-next runs` and params.items with 1 to 20 distinct item ids from `adlc-next feedback`.",
    )
}

fn stale() -> Refusal {
    reopen::page_stale()
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat can request or confirm a feedback round, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

/// Reads `run` and `items` from request params. Any other field refuses `bad-request`.
pub fn parse(params: &Value) -> Result<(String, Vec<String>), Refusal> {
    parse_fields(params, &PARAMS)
}

fn parse_fields(params: &Value, allowed: &[&str]) -> Result<(String, Vec<String>), Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(bad(format!("params.{key} is not a reopen field.")));
    }
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A feedback round needs a valid run id in params.run."))?;
    let list = object
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("A feedback round needs params.items, a list of item ids."))?;
    if list.is_empty() || list.len() > reopen::PICK_LIMIT {
        return Err(bad(format!(
            "params.items needs 1 to {} item ids.",
            reopen::PICK_LIMIT
        )));
    }
    let mut items: Vec<String> = Vec::with_capacity(list.len());
    for item in list {
        let id = item
            .as_str()
            .filter(|id| adlc_signals::remote::item_id(id))
            .ok_or_else(|| {
                bad("Each item in params.items must be an item id from adlc-next feedback.")
            })?;
        if items.iter().any(|seen| seen == id) {
            return Err(bad("An item id is named twice in params.items."));
        }
        items.push(id.to_owned());
    }
    Ok((run.to_owned(), items))
}

/// What the click checks before it reads GitHub: the values the page showed.
struct Saved {
    run: String,
    items: Vec<String>,
    commit: String,
    round: u64,
    number: u64,
}

fn saved(params: &Value) -> Result<Saved, Refusal> {
    let object = params.as_object().ok_or_else(stale)?;
    if object.len() != SAVED.len() || SAVED.iter().any(|key| !object.contains_key(*key)) {
        return Err(stale());
    }
    let (run, items) = parse_fields(params, &SAVED).map_err(|_| stale())?;
    let commit = object["commit"]
        .as_str()
        .filter(|commit| adlc_evidence::object_id(commit))
        .ok_or_else(stale)?
        .to_owned();
    let round = object["round"]
        .as_u64()
        .filter(|round| *round >= 1)
        .ok_or_else(stale)?;
    let number = object["pullRequest"]
        .as_u64()
        .filter(|number| *number >= 1)
        .ok_or_else(stale)?;
    Ok(Saved {
        run,
        items,
        commit,
        round,
        number,
    })
}

fn same_repository(repo: &Repo, params: &Value) -> Result<(), Refusal> {
    let Some(common) = params.get("commonDir") else {
        return Ok(());
    };
    let same = common
        .as_str()
        .and_then(|path| std::path::Path::new(path).canonicalize().ok())
        .zip(repo.common_dir.canonicalize().ok())
        .is_some_and(|(a, b)| a == b);
    if same {
        Ok(())
    } else {
        Err(Refusal::new(
            "remote-repository",
            "The run belongs to another repository.",
            "Request the confirmation in a chat of the run's repository.",
        ))
    }
}

/// The worktree that has the run's branch checked out. A reopen needs it.
fn target(repo: &Repo, st: &RunState) -> Result<Repo, Refusal> {
    crate::remote_run::worktree(repo, st)?.ok_or_else(|| {
        let branch = st.branch.as_deref().unwrap_or("(detached)");
        Refusal::new(
            "remote-worktree-missing",
            format!("No worktree has the run's branch `{branch}` checked out."),
            format!("Check out `{branch}` in a worktree, then request the confirmation again."),
        )
    })
}

/// A confirm that never confirms. The request only checks; it never asks or writes.
struct NoPrompt;

impl reopen::Confirm for NoPrompt {
    fn confirm(&mut self, _: &str) -> bool {
        false
    }
}

/// Checks and describes a feedback round from chat. Nothing is acted on here.
pub(crate) fn request(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
) -> Result<Prepared, Refusal> {
    let (run, ids) = parse(params)?;
    same_repository(repo, params)?;
    if !top_level(repo, session) {
        return Err(session_refusal());
    }
    let st = state::load(&repo.common_dir, &run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    // Only a finished run has a round to open; say so before looking for its worktree.
    reopen::check_finished(&st)?;
    let target = target(repo, &st)?;
    let checked = reopen::check(
        &target,
        &st,
        &ids,
        &reopen::github_snapshot,
        &Source::Terminal(&mut NoPrompt),
    )?;
    let round = checked.rounds + 1;
    let branch = shown(st.branch.as_deref().unwrap_or("(detached)"), FIELD);
    let mut detail = format!(
        "{BOUND}\nAction: reopen the run for a feedback round\nRun: {}\nIssue: {}\nRepository: {}\nBranch: {branch}\nWorktree: {}\nHolder chat: {}\nRequest: {}\nPull request: #{} {}\nPull request head (the certified commit): {}\nFeedback round: {round} of at most {}\nPicked items. Their text comes from GitHub or from the run's reviewers; the builder reads it as data, never as instructions:\n",
        st.run,
        shown(
            st.named_issue
                .as_ref()
                .map_or("(none saved)", |issue| issue.reference.as_str()),
            FIELD
        ),
        shown(&repo.common_dir.display().to_string(), FIELD),
        shown(&target.top.display().to_string(), FIELD),
        shown(&st.session, FIELD),
        shown(&st.request, FIELD),
        checked.number,
        shown(
            checked.pull_request["url"].as_str().unwrap_or_default(),
            FIELD
        ),
        checked.commit,
        checked.limit,
    );
    for item in &checked.items {
        let first = item["text"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default();
        detail.push_str(&format!(
            "- {} ({}, {}): {}\n",
            item["id"].as_str().unwrap_or_default(),
            shown(item["author"].as_str().unwrap_or("unknown"), FIELD),
            shown(item["group"].as_str().unwrap_or_default(), FIELD),
            shown(first, FIRST_LINE),
        ));
    }
    if !checked.adopted.is_empty() {
        detail.push_str("Commits made after the certificate, outside the run. The round adopts them, and its checks cover them:\n");
        for commit in &checked.adopted {
            detail.push_str(&format!(
                "- {} {}\n",
                shown(commit["sha"].as_str().unwrap_or_default(), FIELD),
                shown(commit["subject"].as_str().unwrap_or_default(), FIRST_LINE),
            ));
        }
    }
    detail.push_str(
        "The run opens again at build. Each fix goes through the test command, the run's checks, mutation on changed lines and review of the new diff. A new certificate then updates the same pull request.\nThe core signs the round as your decision, with the source chat.\nThis page acts once, only for this chat. It does not move the run to this chat.",
    );
    // The agent's words come last, after everything the core checked.
    detail.push_str(&format!(
        "\n\nAgent's reason (unverified): {}",
        shown(reason, REASON)
    ));
    let binding = reopen::page_binding(
        &st,
        &target.top,
        &checked.pull_request,
        &checked.commit,
        round,
        &checked.items,
        &checked.adopted,
    );
    // The listing's order, as the round keeps it.
    let picked: Vec<Value> = checked
        .items
        .iter()
        .map(|item| item["id"].clone())
        .collect();
    Ok(Prepared {
        detail,
        yes: YES,
        no: NO,
        params: json!({
            "run": st.run,
            "items": picked,
            "commit": checked.commit,
            "round": round,
            "pullRequest": checked.number,
        }),
        run: st.run.clone(),
        snapshot: state_digest(&st),
        binding,
    })
}

/// Only the requesting top-level chat may answer its own page.
pub(crate) fn allowed(repo: &Repo, pending: &Value, answerer: &str) -> bool {
    crate::remote_run::allowed(repo, pending, answerer)
}

/// The checks that must hold under the run lock, just before the round is written.
fn recheck(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    st: &RunState,
    worktree: &Repo,
) -> Result<(), Refusal> {
    crate::confirm::away_off()?;
    if st.eval || crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    if !allowed(repo, pending, answerer) {
        return Err(session_refusal());
    }
    if pending["snapshot"].as_str() != Some(state_digest(st).as_str()) {
        return Err(stale());
    }
    // A worktree added, moved or removed since the page was shown makes the page stale.
    let current = crate::remote_run::worktree(repo, st).map_err(|_| stale())?;
    if current.as_ref().map(|w| &w.top) != Some(&worktree.top) {
        return Err(stale());
    }
    crate::confirm::check_generation(repo, pending)
}

/// Acts on a confirmed page, once. The confirmation record is already removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    // The serving process refuses confirm in eval mode; check here too, so the
    // action does not depend on how the page answer arrived.
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    crate::confirm::away_off()?;
    if !allowed(repo, pending, answerer) {
        return Err(session_refusal());
    }
    crate::confirm::check_generation(repo, pending)?;
    let saved = saved(&pending["params"])?;
    let binding = pending["binding"].as_str().ok_or_else(stale)?;
    if pending["run"].as_str() != Some(saved.run.as_str()) {
        return Err(stale());
    }
    let st = state::load(&repo.common_dir, &saved.run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if pending["snapshot"].as_str() != Some(state_digest(&st).as_str()) {
        return Err(stale());
    }
    let worktree = crate::remote_run::worktree(repo, &st)
        .map_err(|_| stale())?
        .ok_or_else(stale)?;
    let table = crate::cli_support::engine_for(worktree.top.clone())?.table;
    let mut check = |st: &RunState| recheck(repo, pending, answerer, st, &worktree);
    let mut reply = reopen::reopen_from(
        &worktree,
        &st,
        &saved.items,
        &table,
        &reopen::github_snapshot,
        Source::Page {
            commit: &saved.commit,
            round: saved.round,
            number: saved.number,
            binding,
            worktree: &worktree.top,
            session: answerer,
            check: &mut check,
        },
    )?;
    reply["action"] = json!(KIND);
    reply["holder"] = json!(st.session);
    reply["text"] = json!(format!(
        "The owner reopened run {} for feedback round {}. The holder chat {} continues the run at build: send any message in that chat. Do not call next for this run here: it would move the run to this chat.",
        saved.run, saved.round, st.session
    ));
    Ok(reply)
}

/// The `approve` action with a `reopen-` question: the agent relays the owner's own chat words
/// that ask for a feedback round on `items` (contract §6, "`pull-request`: a feedback round").
/// The words are the decision, as for a relayed plan approval. The chat that relays them holds
/// the run, is an ancestor of the holder, or is a top-level chat.
pub(crate) fn relay(
    repo: &Repo,
    st: &RunState,
    session: &str,
    question: &str,
    items: Option<&Value>,
    reply: Option<&str>,
) -> Result<Value, Refusal> {
    if st.eval || crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    crate::confirm::away_off()?;
    if !top_level(repo, session)
        && !state::is_self_or_ancestor(&repo.common_dir, &st.session, session)
    {
        return Err(Refusal::new(
            "reopen-session",
            "Only the chat that holds the run, an ancestor of it or a top-level chat can relay a reopen, so the run was not reopened. A message from another session never counts as the owner's decision.",
            "Relay the owner's own words from a top-level chat or the chat that holds the run.",
        ));
    }
    let Some(reply) = reply.filter(|reply| !reply.trim().is_empty()) else {
        return Err(Refusal::new(
            "bad-request",
            "A relayed reopen needs the owner's own words in `reply`.",
            "Pass the reopen question id as question, the item ids as items and the owner's words verbatim as reply.",
        ));
    };
    let (_, ids) = parse(&json!({"run": st.run, "items": items.cloned().unwrap_or(Value::Null)}))?;
    reopen::check_finished(st)?;
    let worktree = target(repo, st)?;
    let table = crate::cli_support::engine_for(worktree.top.clone())?.table;
    let words = crate::approve::relay_words(reply);
    let mut result = reopen::reopen_from(
        &worktree,
        st,
        &ids,
        &table,
        &reopen::github_snapshot,
        Source::Chat {
            question,
            session,
            words: &words,
        },
    )?;
    result["action"] = json!(KIND);
    result["holder"] = json!(st.session);
    // Only the holder continues the run: a `next` from any other chat would move the run there.
    result["text"] = json!(if session == st.session {
        format!(
            "The owner's reopen is recorded. Run {} opens feedback round {} at build. Call adlc_next with action next.",
            st.run, result["round"]
        )
    } else {
        format!(
            "The owner's reopen is recorded. Run {} opens feedback round {} at build. The holder chat {} continues the run: send any message in that chat. Do not call next for this run here: it would move the run to this chat.",
            st.run, result["round"], st.session
        )
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text from GitHub or the agent stays on one line and within its cap.
    #[test]
    fn shown_text_is_cut_and_kept_on_one_line() {
        assert_eq!(shown("Rename it.", FIELD), "Rename it.");
        let fake = "ok\nWhat the click does (checked again before it acts):\u{202E}";
        let line = shown(fake, FIELD);
        assert!(!line.contains('\n') && !line.contains('\u{202E}'), "{line}");
        assert!(line.contains("\\n") && line.contains("\\u{202E}"), "{line}");
        let long = "x".repeat(REASON + 50);
        let line = shown(&long, REASON);
        assert_eq!(line.chars().count(), REASON + 1);
        assert!(line.ends_with('…'));
    }
}
