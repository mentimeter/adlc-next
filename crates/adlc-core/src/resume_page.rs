//! A resumption of a stopped run from chat: confirm kind `resume` (contract §7.1, "Resume a
//! stopped run: `adlc-next resume`").
//!
//! The owner confirms on the core's page, in a top-level chat, the resumption that
//! `adlc-next resume` asks about in a terminal. The page shows the same text. The click runs the
//! same checks in the checkout of the run's branch, and goes on only when the resumption's own
//! text is still the one that the page showed.
use crate::{git::Repo, refusal::Refusal, state};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "resume";
pub(crate) const YES: &str = "Yes, resume the stopped run";
pub(crate) const NO: &str = "Keep the run stopped";
const BOUND: &str = "What the click does (checked again before it acts):";
const REASON: usize = 300;

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.run with the id of the stopped run.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "confirmation-stale",
        "The run or its branch changed after the page was shown, so the run stays stopped.",
        "Request a new confirmation with kind resume to read the current state.",
    )
    .for_owner()
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat can request or confirm a resumption, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

/// An eval process never resumes a run, as `adlc-next resume` refuses it in a terminal.
fn eval_refusal() -> Refusal {
    Refusal::new(
        "resume-eval",
        "An eval run cannot resume.",
        "Start a new eval run.",
    )
    .for_owner()
}

/// A checked request, in the canonical form that the page binds.
pub fn parse(params: &Value) -> Result<Value, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| key.as_str() != "run") {
        return Err(bad(format!("params.{key} is not a resume field.")));
    }
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A resumption needs a valid run id in params.run."))?;
    Ok(json!({"run": run}))
}

/// The checkout where the resumption runs: the worktree that has the run's branch checked out,
/// or else the requesting checkout, where the checks refuse `resume-branch`.
fn checkout(repo: &Repo, st: &state::RunState) -> Repo {
    if repo.branch.is_some() && repo.branch == st.branch {
        return repo.clone();
    }
    crate::remote_run::worktree(repo, st)
        .ok()
        .flatten()
        .unwrap_or_else(|| repo.clone())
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

/// The text of the resumption in `target`, after the checks of `adlc-next resume`.
fn text(target: &Repo, run: &str) -> Result<String, Refusal> {
    let st = state::load(&target.common_dir, run)?;
    crate::resume::check(target, &st)?;
    let dir = state::run_dir(&target.common_dir, run);
    let step = st
        .stopped_step
        .clone()
        .or_else(|| state::step_id(&dir, st.open));
    Ok(crate::resume::prompt(target, &st, step.as_deref()))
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
        return Err(eval_refusal());
    }
    let run = parsed["run"].as_str().unwrap_or_default().to_owned();
    let st = state::load(&repo.common_dir, &run)?;
    let target = checkout(repo, &st);
    let text = text(&target, &run)?;
    let cut: String = reason.chars().take(REASON).collect();
    let mut shown_reason = crate::remote_run::one_line(&cut);
    if reason.chars().count() > REASON {
        shown_reason.push('…');
    }
    let detail = format!("{BOUND}\n{text}\n\nAgent's reason (unverified): {shown_reason}");
    let bound = json!({
        "request": parsed,
        "worktree": target.top.to_string_lossy(),
        "text": text,
    });
    Ok(Prepared {
        detail,
        snapshot: digest(&bound),
        params: bound,
        run,
    })
}

/// Resumes the run only when its text is the one that the page showed.
struct PageConfirm<'a> {
    shown: &'a str,
}

impl crate::resume::Confirm for PageConfirm<'_> {
    fn confirm(&mut self, text: &str) -> bool {
        text == self.shown
    }
}

/// Resumes the run of a clicked, current page, once. The confirmation record is already
/// removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(eval_refusal());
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
    let st = state::load(&repo.common_dir, run)?;
    let target = checkout(repo, &st);
    if target.top.to_string_lossy() != params["worktree"].as_str().unwrap_or_default() {
        return Err(stale());
    }
    let table = crate::cli_support::step_table()?;
    let mut confirm = PageConfirm {
        shown: params["text"].as_str().unwrap_or_default(),
    };
    // Under the run lock, the page must still be the current one.
    let mut current = || crate::confirm::check_generation(repo, pending);
    let mut reply = crate::resume::resume_from(
        &target,
        &table,
        Some(run),
        &mut confirm,
        crate::resume::Source::Page {
            session: answerer,
            current: &mut current,
        },
    )
    .map_err(|refusal| {
        if refusal.code == "resume-cancelled" {
            stale()
        } else {
            refusal
        }
    })?;
    reply["kind"] = json!(KIND);
    reply["text"] = json!(format!(
        "Run {run} is open again at step {}. Call next, then done for the step: its checks run again in full.",
        reply["step"].as_str().unwrap_or("(unknown)")
    ));
    Ok(reply)
}
