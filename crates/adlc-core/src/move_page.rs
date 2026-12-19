//! A move onto a newer base from chat: confirm kind `move` (contract §7.1, "Move an approved
//! run onto a newer base").
//!
//! The owner confirms on the core's page, in a top-level chat, the move that `adlc-next move`
//! asks about in a terminal. The page shows the same text. The click runs the move in the
//! worktree of the run's branch, and goes on only when the move's own text is still the one
//! that the page showed.
use crate::{git::Repo, refusal::Refusal, state};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "move";
pub(crate) const YES: &str = "Yes, move this run";
pub(crate) const NO: &str = "Keep the run where it is";
const BOUND: &str = "What the click does (checked again before it acts):";
const REASON: usize = 300;
/// The text of the page for an interrupted move.
const RECOVER: &str = "An earlier move of this run stopped before it finished. The click finishes a move that signed its statement, and undoes one that did not. Nothing else changes.";

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.run with the id of an approved run at build or a later step before the certificate.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "move-stale",
        "The run, its branch or origin's default branch changed after the page was shown, so nothing moved.",
        "Request a new confirmation with kind move to read the current state.",
    )
    .for_owner()
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat can request or confirm a move, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

/// A checked request, in the canonical form that the page binds.
pub fn parse(params: &Value) -> Result<Value, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| key.as_str() != "run") {
        return Err(bad(format!("params.{key} is not a move field.")));
    }
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A move needs a valid run id in params.run."))?;
    Ok(json!({"run": run}))
}

/// Where the move runs, and the digest of an interrupted move's journal. A move runs in the
/// worktree that has the run's branch checked out. An interrupted move can leave no checkout on
/// the branch, and its recovery reads only the journal, so it runs from this checkout.
fn checkout(repo: &Repo, run: &str) -> Result<(Repo, Option<String>), Refusal> {
    let st = state::load(&repo.common_dir, run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if let Some(journal) = crate::base_move::journal_digest(repo, run)? {
        return Ok((repo.clone(), Some(journal)));
    }
    let target = crate::remote_run::worktree(repo, &st)?.ok_or_else(|| {
        Refusal::new(
            "remote-worktree-missing",
            format!(
                "No worktree has the branch `{}` of run {run} checked out.",
                st.branch.as_deref().unwrap_or("(detached)")
            ),
            "Check out the run's branch in a worktree, then request the confirmation again.",
        )
    })?;
    Ok((target, None))
}

/// What the request shows and binds.
pub(crate) struct Prepared {
    pub detail: String,
    pub params: Value,
    pub run: String,
    pub snapshot: String,
}

fn digest(params: &Value) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(params).expect("params serialize"))
}

/// Checks a request and builds its page. Nothing moves.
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
    let run = parsed["run"].as_str().unwrap_or_default().to_owned();
    let (target, journal) = checkout(repo, &run)?;
    let text = match journal {
        Some(_) => None,
        None => crate::base_move::preview(&target.top, &run)?,
    };
    let cut: String = reason.chars().take(REASON).collect();
    let mut shown_reason = crate::remote_run::one_line(&cut);
    if reason.chars().count() > REASON {
        shown_reason.push('…');
    }
    let detail = format!(
        "{BOUND}\n{}\n\nAgent's reason (unverified): {shown_reason}",
        text.as_deref().unwrap_or(RECOVER)
    );
    let bound = json!({
        "request": parsed,
        "worktree": target.top.to_string_lossy(),
        "text": text,
        "journal": journal,
    });
    Ok(Prepared {
        detail,
        snapshot: digest(&bound),
        params: bound,
        run,
    })
}

/// Runs the move only when its text is the one that the page showed.
struct PageConfirm<'a> {
    shown: &'a str,
}

impl crate::base_move::Confirm for PageConfirm<'_> {
    fn confirm(&mut self, text: &str) -> bool {
        text == self.shown
    }
}

/// Moves the run of a clicked, current page, once. The confirmation record is already
/// removed.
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
    let parsed = parse(&params["request"]).map_err(|_| stale())?;
    let run = parsed["run"].as_str().unwrap_or_default();
    let (target, journal) = checkout(repo, run).map_err(|_| stale())?;
    if target.top.to_string_lossy() != params["worktree"].as_str().unwrap_or_default()
        || journal.as_deref() != params["journal"].as_str()
    {
        return Err(stale());
    }
    // An interrupted move recovers without a question, so the page must have shown that journal.
    // Otherwise the move's own text must still be the one that the page showed.
    let shown = params["text"].as_str();
    if journal.is_none() && crate::base_move::preview(&target.top, run)?.as_deref() != shown {
        return Err(stale());
    }
    let mut confirm = PageConfirm {
        shown: shown.unwrap_or_default(),
    };
    // Under the run lock, the page must still be the current one.
    let mut current = || crate::confirm::check_generation(repo, pending);
    let mut reply = crate::base_move::run_checked(
        &target.top,
        Some(run),
        &mut confirm,
        Some(journal.as_deref()),
        &mut current,
    )
    .map_err(|refusal| {
        if refusal.code == "move-cancelled" {
            stale()
        } else {
            refusal
        }
    })?;
    reply["kind"] = json!(KIND);
    if reply.get("text").is_none() {
        reply["text"] = json!(reply["next"].clone());
    }
    Ok(reply)
}
