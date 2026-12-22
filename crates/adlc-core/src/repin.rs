//! Re-pinning a run's routes (contract §8, "Re-pinning a run's routes").
//!
//! A run pins its route variables at start. When a later call refuses `route-changed` and
//! the values differ only in proxy addresses, the core keeps the call's values as a pending
//! re-pin. Only the owner can accept it: in their terminal, with a signed remote decision,
//! or in the chat where the run's trusted base allows chat approval. An opted-in leader chat
//! can accept it in the owner's place, as the leader's. The run's agent never re-pins, and
//! nothing re-pins by itself.
use crate::{
    git::Repo,
    refusal::Refusal,
    routes::{self, Snapshot},
    state::{self, PendingRepin, RouteRepin, RunState, RunStatus},
};
use serde_json::{Value, json};

/// The word that the owner types in the terminal to accept a re-pin.
pub const CONFIRM_WORD: &str = "repin";

/// How the owner decided a re-pin.
pub enum Route<'a> {
    /// `adlc-next repin` in the owner's own terminal, with the new proxy addresses that the
    /// owner read.
    Terminal { addresses: &'a [String] },
    /// A signed remote decision, by its id, with the new proxy addresses that it signs.
    Remote {
        decision: &'a str,
        addresses: &'a [String],
    },
    /// The owner's own words in the chat, relayed where the run base allows chat approval.
    /// The relaying call must carry the pending values.
    Chat { reply: String, now: &'a Snapshot },
    /// The owner's click on the core's page in a top-level chat, with the new proxy addresses
    /// that the page showed.
    Page {
        addresses: &'a [String],
        session: &'a str,
    },
    /// An opted-in leader chat, in the owner's place, with the new proxy addresses that its
    /// leaderCall names (contract §12, "Leader answers"). It is recorded as the leader's.
    Leader {
        addresses: &'a [String],
        mark: &'a crate::leader_answer::LeaderMark,
    },
}

impl Route<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Terminal { .. } => "terminal",
            Self::Remote { .. } => "remote",
            Self::Chat { .. } => "chat",
            Self::Page { .. } => "page",
            Self::Leader { .. } => "leader",
        }
    }
}

/// Records a refused route snapshot and, when safe, an owner re-pin offer. Another snapshot
/// replaces both records, so an earlier decision no longer binds. Values stay hashed.
pub(crate) fn record_route_change(repo: &Repo, run: &str, now: &Snapshot) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = match state::lock(&dir) {
        Ok(lock) => lock,
        Err(error) if state::nonblocking_run_locks() && error.code == "run-busy" => {
            return Err(error);
        }
        Err(_) => return Ok(()),
    };
    let Ok(mut st) = state::load(&repo.common_dir, run) else {
        return Ok(());
    };
    if st.eval || st.status != RunStatus::Open {
        return Ok(());
    }
    let Some(pinned) = st.routes.as_ref() else {
        return Ok(());
    };
    let changed = routes::differences(pinned, now);
    if changed.is_empty() {
        if st.routes_pending.is_some() || st.route_change.is_some() {
            st.routes_pending = None;
            st.route_change = None;
            let _ = state::save_atomic(&dir, &st);
        }
        return Ok(());
    }
    let digest = routes::snapshot_digest(now);
    let pending = routes::repin(pinned, now).map(|offer| PendingRepin {
        routes: now.clone(),
        question: offer.question,
        digest: offer.digest,
        at: crate::engine::now_millis(),
    });
    let same_offer =
        st.routes_pending.as_ref().map(|p| &p.digest) == pending.as_ref().map(|p| &p.digest);
    let same_change = st
        .route_change
        .as_ref()
        .is_some_and(|change| change.snapshot_digest == digest);
    if same_offer && same_change {
        return Ok(());
    }
    st.routes_pending = pending;
    if !same_change {
        st.route_change = Some(state::RouteChange {
            snapshot_digest: digest,
            changed,
            notified: false,
            at: crate::engine::now_millis(),
        });
    }
    let _ = state::save_atomic(&dir, &st);
    Ok(())
}

/// Clears offers for routes that again match the run's pin. A stale owner decision must not
/// re-pin values that the run no longer uses.
pub(crate) fn clear_restored(repo: &Repo, run: &str, current: &Snapshot) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = match state::lock(&dir) {
        Ok(lock) => lock,
        Err(error) if state::nonblocking_run_locks() && error.code == "run-busy" => {
            return Err(error);
        }
        Err(_) => return Ok(()),
    };
    let Ok(mut st) = state::load(&repo.common_dir, run) else {
        return Ok(());
    };
    if st.status != RunStatus::Open || st.routes.as_ref() != Some(current) {
        return Ok(());
    }
    if st.routes_pending.is_none() && st.route_change.is_none() {
        return Ok(());
    }
    st.routes_pending = None;
    st.route_change = None;
    let _ = state::save_atomic(&dir, &st);
    Ok(())
}

/// The pending re-pin of `st` that still applies to its pin, with what it changes.
pub fn pending(st: &RunState) -> Option<(&PendingRepin, routes::Repin)> {
    let pending = st.routes_pending.as_ref()?;
    let offer = routes::repin(st.routes.as_ref()?, &pending.routes)?;
    (offer.digest == pending.digest && offer.question == pending.question)
        .then_some((pending, offer))
}

fn none_pending(run: &str) -> Refusal {
    Refusal::new(
        "no-repin",
        format!("Run {run} has no re-pin that the owner can accept now, so nothing changed."),
        "Let the agent call next with the new values. When the core refuses route-changed and offers a re-pin, accept the question id that the refusal names.",
    )
    .for_owner()
}

fn stale(run: &str, current: &str) -> Refusal {
    Refusal::new(
        "repin-stale",
        format!(
            "The re-pin is not the one that run {run} offers now, so nothing changed. The run offers `{current}`."
        ),
        "Read the run's current re-pin offer from the agent's latest route-changed refusal, then decide that one.",
    )
    .for_owner()
}

/// Accepts the owner's re-pin `question` of `run`, with the re-pin digest `digest` when the
/// decision names one. Under the run lock, the run must be open and real, its pending re-pin
/// must be this one, and the pin must not have moved since the offer. Then the pending values
/// become the run's pin, and the run state, the run log and the run record hold the
/// re-pin with digests and part names only.
pub(crate) fn apply(
    repo: &Repo,
    run: &str,
    question: &str,
    digest: Option<&str>,
    route: Route<'_>,
) -> Result<RouteRepin, Refusal> {
    apply_checked(repo, run, question, digest, route, &mut || Ok(()))
}

/// [`apply`], where `check` runs under the run lock after the offer checks and before the write.
/// The core's page passes the check that it is still the current page.
pub(crate) fn apply_checked(
    repo: &Repo,
    run: &str,
    question: &str,
    digest: Option<&str>,
    route: Route<'_>,
    check: &mut dyn FnMut() -> Result<(), Refusal>,
) -> Result<RouteRepin, Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let mut st = state::load(&repo.common_dir, run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != RunStatus::Open {
        return Err(Refusal::new(
            "run-closed",
            format!("Run {run} is not open, so its routes stay as they are."),
            "Start a new run for new work.",
        )
        .for_owner());
    }
    let Some((pending, offer)) = pending(&st) else {
        return Err(none_pending(run));
    };
    if pending.question != question || digest.is_some_and(|digest| digest != pending.digest) {
        return Err(stale(run, &pending.question));
    }
    if let Route::Terminal { addresses }
    | Route::Remote { addresses, .. }
    | Route::Page { addresses, .. }
    | Route::Leader { addresses, .. } = &route
        && let Some(pinned) = st.routes.as_ref()
        && let Err(reason) = routes::check_addresses(pinned, &pending.routes, addresses)
    {
        return Err(address_refusal(&reason));
    }
    if let Route::Chat { now, .. } = &route
        && **now != pending.routes
    {
        return Err(Refusal::new(
            "repin-stale",
            "The relaying call does not carry the values of the re-pin offer, so nothing changed.",
            "Call next with the values that the owner accepted. If the core then offers another re-pin, ask the owner about that one.",
        )
        .for_owner());
    }
    check()?;
    let routes = pending.routes.clone();
    let at = crate::engine::now_millis();
    let (decision, reply, session) = match &route {
        Route::Terminal { .. } => (None, None, None),
        Route::Remote { decision, .. } => (Some((*decision).to_string()), None, None),
        Route::Chat { reply, .. } => (None, Some(reply.clone()), None),
        Route::Page { session, .. } => (None, None, Some((*session).to_string())),
        Route::Leader { mark, .. } => (None, None, Some(mark.session.clone())),
    };
    let entry = RouteRepin {
        question: offer.question,
        from: offer.from,
        to: offer.to,
        changed: offer.changed,
        route: route.name().to_string(),
        decision,
        reply,
        session,
        at,
    };
    st.routes = Some(routes);
    st.routes_pending = None;
    st.route_change = None;
    st.route_repins.push(entry.clone());
    if let Route::Leader { mark, .. } = &route {
        st.leader_decisions
            .push(mark.decision(&entry.question, "repin", "accept", at));
    }
    state::save_atomic(&dir, &st).map_err(|error| {
        Refusal::new(
            "state-io",
            format!("Cannot save the re-pin of run {run}: {error}. The routes did not change."),
            "Check that the run folder can be written, then decide the re-pin again.",
        )
        .for_owner()
    })?;
    let mut logged = json!({
        "ts": at,
        "event": "route-repin",
        "question": entry.question,
        "from": entry.from,
        "to": entry.to,
        "changed": entry.changed,
        "route": entry.route,
        "decision": entry.decision,
        "session": entry.session,
    });
    if let Route::Leader { mark, .. } = &route {
        logged["reason"] = json!(mark.reason);
    }
    let _ = state::append_log(&dir, &logged);
    Ok(entry)
}

/// The refusal of a relayed re-pin that the run's trusted base does not allow.
pub fn chat_off() -> Refusal {
    Refusal::new(
        crate::chat_approval::OFF,
        "The run's trusted base does not allow chat approval (humanGates.chatApproval), so the agent cannot relay a re-pin and nothing changed.",
        "Ask the owner to accept the re-pin on the core's page in an OpenCode chat (confirm kind repin), or with the repin --remote command of the route-changed refusal from their own clone, or with the adlc-next repin command in their own terminal. Otherwise the owner stops the run and starts a new one.",
    )
    .for_owner()
}

/// The adlc_next action `approve` with a `routes-` question: the agent relays the owner's own
/// chat words that accept a re-pin. Only where the run's trusted base allows chat approval,
/// only from the chat that holds the run, and only from a call that carries the offered
/// values `now`.
pub(crate) fn chat(
    repo: &Repo,
    st: &RunState,
    session: &str,
    question: &str,
    reply: Option<&str>,
    now: &Snapshot,
) -> Result<Value, Refusal> {
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if !crate::chat_approval::allowed_by_base(repo, st) {
        return Err(chat_off());
    }
    if !state::is_self_or_ancestor(&repo.common_dir, &st.session, session) {
        return Err(Refusal::new(
            "repin-session",
            "This chat does not hold the run, so nothing changed. A message from another session never decides a re-pin.",
            "Relay the owner's own words from the chat that holds the run.",
        ));
    }
    let Some(reply) = reply.filter(|reply| !reply.trim().is_empty()) else {
        return Err(Refusal::new(
            "bad-request",
            "A relayed re-pin needs the owner's own words in `reply`.",
            "Pass the re-pin question id as question and the owner's words verbatim as reply.",
        ));
    };
    let entry = apply(
        repo,
        &st.run,
        question,
        None,
        Route::Chat {
            reply: crate::approve::relay_words(reply),
            now,
        },
    )?;
    Ok(json!({
        "ok": true,
        "run": st.run,
        "repin": entry.question,
        "text": "The owner's re-pin is recorded. The run now pins the new route values. Call adlc_next with action next.",
    }))
}

/// The refusal of proxy addresses that are not the ones that the re-pin offers.
pub fn address_refusal(reason: &str) -> Refusal {
    Refusal::new(
        "repin-address",
        format!("The proxy addresses do not match the re-pin offer, so nothing changed. {reason}"),
        "Copy the repin command with its --address values from the agent's latest route-changed refusal, check each address, then run it again.",
    )
    .for_owner()
}

/// The text that the owner reads before a re-pin: the run, the new proxy addresses that the
/// core checked against the offer, the changed parts and the digests.
pub fn describe(run: &str, offer: &routes::Repin, addresses: &[String]) -> String {
    format!(
        "Run {run} started with other route values. The agent's calls now carry new values of {}.\nNew proxy address: {}\nOld proxy address: held only as a digest since run start, so it cannot be shown. Compare the new address with the one that you expect.\nRe-pin {}: the run's routes move from {} to {}.\nAccept only when you know why the values changed, such as a proxy port that the platform moved. The CA variables, the curl program and the gateway variables stay pinned.",
        offer.changed.join(", "),
        addresses.join(", "),
        offer.question,
        offer.from,
        offer.to,
    )
}

/// `adlc-next repin [--run ID]` in a person's terminal: shows the pending re-pin and accepts
/// it when `confirm` returns true.
pub fn terminal(
    repo: &Repo,
    run: Option<&str>,
    addresses: &[String],
    confirm: &mut dyn FnMut(&str) -> bool,
) -> Result<Value, Refusal> {
    let st = match run {
        Some(id) if crate::ids::is_ticket_id(id) => state::load(&repo.common_dir, id)?,
        Some(_) => {
            return Err(Refusal::new(
                "bad-request",
                "The run id is not a ticket id.",
                "Use the run id from the route-changed refusal, then run adlc-next repin --run ID again.",
            ));
        }
        None => repo
            .branch
            .as_deref()
            .and_then(|branch| state::find_run(&repo.common_dir, branch))
            .ok_or_else(|| {
                Refusal::new(
                    "no-run",
                    "No run on this branch.",
                    "Check out the run's branch, or run `adlc-next repin --run T-…`.",
                )
            })?,
    };
    let Some((pending, offer)) = pending(&st) else {
        return Err(none_pending(&st.run));
    };
    let (question, digest) = (pending.question.clone(), pending.digest.clone());
    // The owner sees only addresses that hold the offered parts.
    let checked = st
        .routes
        .as_ref()
        .ok_or_else(|| none_pending(&st.run))
        .and_then(|pinned| {
            routes::check_addresses(pinned, &pending.routes, addresses)
                .map_err(|reason| address_refusal(&reason))
        })?;
    if !confirm(&describe(&st.run, &offer, &checked)) {
        return Err(Refusal::new(
            "repin-declined",
            "The re-pin was not confirmed, so the routes did not change.",
            "Run adlc-next repin again and type repin to accept, or stop the run.",
        )
        .for_owner());
    }
    let entry = apply(
        repo,
        &st.run,
        &question,
        Some(&digest),
        Route::Terminal {
            addresses: &checked,
        },
    )?;
    Ok(json!({
        "ok": true,
        "run": st.run,
        "repin": entry.question,
        "text": format!("Run {} now pins the new route values. The agent can call next again.", st.run),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn proxy(port: &str) -> Value {
        routes::proxy_held(std::ffi::OsStr::new(&format!("http://127.0.0.1:{port}")))
    }

    fn snapshot(port: &str) -> Snapshot {
        BTreeMap::from([
            (
                routes::CURL_PROGRAM.to_string(),
                json!(format!("sha256:{}", "a".repeat(64))),
            ),
            ("HTTPS_PROXY".to_string(), proxy(port)),
        ])
    }

    fn state_with(pinned: Snapshot, now: Option<Snapshot>) -> RunState {
        let mut st: RunState = serde_json::from_value(json!({
            "run": "T-01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "request": "synthetic",
            "session": "s",
            "open": 0,
            "status": "open",
            "flail": {},
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
        }))
        .unwrap();
        st.routes = Some(pinned.clone());
        if let Some(now) = now {
            let offer = routes::repin(&pinned, &now).unwrap();
            st.routes_pending = Some(PendingRepin {
                routes: now,
                question: offer.question,
                digest: offer.digest,
                at: 1,
            });
        }
        st
    }

    #[test]
    fn a_pending_re_pin_holds_only_while_the_pin_is_the_one_it_was_offered_for() {
        let st = state_with(snapshot("9"), Some(snapshot("10")));
        let (_, offer) = pending(&st).unwrap();
        assert_eq!(offer.changed, ["HTTPS_PROXY (port)"]);
        let mut moved = st.clone();
        moved.routes = Some(snapshot("11"));
        assert!(pending(&moved).is_none());
        let mut forged = st.clone();
        forged.routes_pending.as_mut().unwrap().routes = snapshot("12");
        assert!(pending(&forged).is_none(), "the digest binds the values");
    }

    #[test]
    fn the_description_shows_the_checked_new_address_and_no_old_value() {
        let offer = routes::repin(&snapshot("9"), &snapshot("10")).unwrap();
        let shown = ["HTTPS_PROXY=http://127.0.0.1:10".to_string()];
        let text = describe("T-01ARZ3NDEKTSV4RRFFQ69G5FAV", &offer, &shown);
        assert!(text.contains("HTTPS_PROXY (port)"), "{text}");
        assert!(
            text.contains("New proxy address: HTTPS_PROXY=http://127.0.0.1:10"),
            "{text}"
        );
        assert!(
            text.contains("Old proxy address: held only as a digest"),
            "{text}"
        );
    }
}
