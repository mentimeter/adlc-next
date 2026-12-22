//! A re-pin from chat: confirm kind `repin` (contract §8, "Re-pinning a run's routes").
//!
//! The owner accepts the run's current re-pin offer on the core's page in a top-level chat of
//! the run's repository, as the terminal `adlc-next repin` does. The page binds the run, the
//! offer and the new proxy addresses that the core checked. The click accepts the offer only
//! while it is the same one.
use crate::{git::Repo, refusal::Refusal, repin, state};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "repin";
pub(crate) const YES: &str = "Yes, re-pin the routes";
pub(crate) const NO: &str = "Keep the old routes";
const BOUND: &str = "What the click does (checked again before it acts):";
const PARAMS: [&str; 2] = ["run", "addresses"];
const REASON: usize = 300;

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.run with the run id and params.addresses with each NAME=scheme://host[:port] of the route-changed refusal.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "confirmation-stale",
        "The run's re-pin offer changed after the page was shown, so the routes did not change.",
        "Request a new confirmation with kind repin for the offer of the latest route-changed refusal.",
    )
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat can request or confirm a re-pin, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

/// A checked request, in the canonical form that the page binds.
pub fn parse(params: &Value) -> Result<Value, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| !PARAMS.contains(&key.as_str())) {
        return Err(bad(format!("params.{key} is not a re-pin field.")));
    }
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A re-pin needs a valid run id in params.run."))?;
    let addresses = object
        .get("addresses")
        .and_then(Value::as_array)
        .filter(|list| {
            !list.is_empty()
                && list.len() <= 4
                && list
                    .iter()
                    .all(|entry| entry.as_str().is_some_and(adlc_signals::remote::proxy_address))
        })
        .ok_or_else(|| {
            bad("params.addresses needs 1 to 4 entries NAME=scheme://host[:port] of proxy variables.")
        })?;
    Ok(json!({"run": run, "addresses": addresses}))
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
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

/// The run's current offer, with the addresses that the core checked against it.
fn offer(repo: &Repo, parsed: &Value) -> Result<(state::RunState, Value, String), Refusal> {
    let run = parsed["run"].as_str().unwrap_or_default();
    let st = state::load(&repo.common_dir, run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != state::RunStatus::Open {
        return Err(Refusal::new(
            "run-closed",
            format!("Run {run} is not open, so its routes stay as they are."),
            "Start a new run for new work.",
        ));
    }
    let Some((pending, offer)) = repin::pending(&st) else {
        return Err(Refusal::new(
            "no-repin",
            format!("Run {run} has no re-pin that the owner can accept now."),
            "Let the agent call next with the new values. When the core refuses route-changed and offers a re-pin, request the page for that offer.",
        ));
    };
    let pinned = st.routes.as_ref().ok_or_else(stale)?;
    let checked =
        crate::routes::check_addresses(pinned, &pending.routes, &strings(&parsed["addresses"]))
            .map_err(|reason| repin::address_refusal(&reason))?;
    let text = repin::describe(&st.run, &offer, &checked);
    let bound = json!({
        "request": {"run": st.run, "addresses": checked},
        "question": pending.question,
        "digest": pending.digest,
    });
    Ok((st, bound, text))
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
    let (st, bound, text) = offer(repo, &parsed)?;
    let cut: String = reason.chars().take(REASON).collect();
    let mut shown_reason = crate::remote_run::one_line(&cut);
    if reason.chars().count() > REASON {
        shown_reason.push('…');
    }
    let detail = format!(
        "{BOUND}\nAccept the run's re-pin offer, as the terminal re-pin does.\nHolder chat: {}\n{text}\nThis page acts once, only for this chat. It does not move the run to this chat.\n\nAgent's reason (unverified): {shown_reason}",
        crate::remote_run::one_line(&st.session),
    );
    Ok(Prepared {
        detail,
        snapshot: digest(&bound),
        params: bound,
        run: st.run,
    })
}

/// Accepts the offer of a clicked, current page, once. The confirmation record is already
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
    let (st, bound, _) = offer(repo, &parsed).map_err(|_| stale())?;
    if bound != *params {
        return Err(stale());
    }
    let addresses = strings(&params["request"]["addresses"]);
    // Under the run lock, the page must still be the current one.
    let mut current = || crate::confirm::check_generation(repo, pending);
    let entry = repin::apply_checked(
        repo,
        &st.run,
        params["question"].as_str().unwrap_or_default(),
        params["digest"].as_str(),
        repin::Route::Page {
            addresses: &addresses,
            session: answerer,
        },
        &mut current,
    )?;
    // Only the holder continues the run: a `next` from any other chat would move the run there.
    let holder = if answerer == st.session {
        "Call adlc_next with action next.".to_string()
    } else {
        format!(
            "The holder chat {} continues the run: send any message in that chat. Do not call next for this run here: it would move the run to this chat.",
            st.session
        )
    };
    Ok(json!({
        "ok": true,
        "run": st.run,
        "repin": entry.question,
        "kind": KIND,
        "text": format!("The owner's re-pin is recorded. Run {} now pins the new route values. {holder}", st.run),
    }))
}

/// A leader answer that accepts the run's re-pin offer (contract §12, "Leader answers"): the
/// same checks as the page's request, then the same re-pin, recorded as the leader's. No page
/// is shown. The leader's opt-in is checked again under the run lock.
pub(crate) fn leader_confirmed(
    repo: &Repo,
    params: &Value,
    mark: &crate::leader_answer::LeaderMark,
) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    let parsed = parse(params)?;
    let (st, bound, _) = offer(repo, &parsed)?;
    let addresses = strings(&bound["request"]["addresses"]);
    let mut current = || {
        let now = state::load(&repo.common_dir, &st.run)?;
        crate::leader_answer::authorize(repo, &now, &mark.session, true)
    };
    let entry = repin::apply_checked(
        repo,
        &st.run,
        bound["question"].as_str().unwrap_or_default(),
        bound["digest"].as_str(),
        repin::Route::Leader {
            addresses: &addresses,
            mark,
        },
        &mut current,
    )?;
    Ok(json!({
        "ok": true,
        "run": st.run,
        "repin": entry.question,
        "kind": KIND,
        "text": format!("The leader's re-pin is recorded as the leader's, not the owner's. Run {} now pins the new route values. Send the child the one word continue; do not call next from the leader chat.", st.run),
    }))
}
