//! Leader answers (contract §12, "Leader answers"). A leader chat may answer an unsigned wait
//! of a child run in place of the owner, but only when three things hold: the run's trusted
//! base sets `humanGates.leaderAnswers` to `allowed`, the owner clicked the core's
//! `leader-answers` page for this run in the leader chat, and the leader chat is the one that
//! the child run's harness reports. The core records each answer as `leader`, with the leader
//! session and its reason, and never as the owner's.
//!
//! The opt-in comes only from the owner's click on the core's page. A run setting, a personal
//! setting, the start context, an issue, a comment, a child session and the leader's own words
//! cannot turn it on. Any session of the run's tree can turn it off without a click.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, LeaderDecision, RunState, RunStatus},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// The op of a leader answer. Only the harness tools send it: the OpenCode `adlc_next` tool
/// through `adlc-next serve`, and the Claude Code `adlc_next` tool.
pub const OP: &str = "leader-answer";

/// The confirmation kind of the owner's opt-in.
pub const KIND: &str = "leader-answers";

/// The most characters of a leader's reason.
pub const REASON_CHARS: usize = 500;

/// The opt-in's lifetime when the request names none, and its longest lifetime, in hours.
pub const DEFAULT_HOURS: u64 = 8;
pub const MAX_HOURS: u64 = 24;

/// The page's buttons.
pub const YES: &str = "Yes, let the leader chat answer";
pub const NO: &str = "Keep answering myself";

/// The schema of the opt-in record.
const SCHEMA: &str = "adlc.leader-answers/1";

/// The fields of a `leader-answer` request.
const FIELDS: &[&str] = &[
    "op",
    "session",
    "id",
    "run",
    "reason",
    "params",
    "capabilities",
];

/// The fields of the opt-in page's params.
const PARAMS: &[&str] = &["run", "value", "hours"];

/// The confirmation kinds whose decision always stays with the owner, whatever the opt-in.
pub const OWNER_ONLY_KINDS: &[&str] = &[
    KIND,
    "setting",
    crate::remote_page::KIND,
    crate::core_update::KIND,
];

/// What the leader answered with, bound to its session and its own reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaderMark {
    pub session: String,
    pub reason: String,
}

impl LeaderMark {
    /// The run's record of one decision of this leader.
    pub(crate) fn decision(
        &self,
        wait: &str,
        action: &str,
        choice: &str,
        at: u64,
    ) -> LeaderDecision {
        LeaderDecision {
            wait: wait.to_owned(),
            action: action.to_owned(),
            choice: choice.to_owned(),
            session: self.session.clone(),
            reason: self.reason.clone(),
            at,
        }
    }
}

/// The owner's opt-in for one run, written only by the core after the owner's click.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OptIn {
    schema: String,
    run: String,
    holder: String,
    leader: String,
    value: String,
    at: u64,
    expires: u64,
    generation: u64,
}

fn refused(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn bad(message: impl Into<String>) -> Refusal {
    refused(
        "bad-request",
        message,
        format!(
            "Send leader-answer with run, a one-line reason of 1 to {REASON_CHARS} characters in your own words, and params: the leaderCall params of the ask block's option, such as {{run, action, question, answer}}."
        ),
    )
}

/// The refusal where the trusted base does not allow leader answers.
pub fn off() -> Refusal {
    refused(
        "leader-answer-off",
        "The run's trusted base does not allow leader answers (humanGates.leaderAnswers).",
        "Relay the ask block to the owner and use its leaderCall. To allow leader answers, a maintainer sets humanGates.leaderAnswers to allowed in .adlc/config.json on the base branch.",
    )
}

/// The refusal of a decision that stays with the owner.
pub fn not_allowed(what: &str) -> Refusal {
    refused(
        "leader-answer-not-allowed",
        format!("A leader answer cannot {what}. This decision stays with the owner."),
        "Relay the ask block to the owner and use its leaderCall page.",
    )
}

fn session_refusal() -> Refusal {
    refused(
        "leader-answer-session",
        "Only the leader chat that the child run's harness reports can send a leader answer.",
        "Send the leader answer from the leader chat of the child run, or relay the ask block to the owner.",
    )
}

fn not_opted_in() -> Refusal {
    refused(
        "leader-answer-not-opted-in",
        "The owner has not let this leader chat answer for this run, or the opt-in expired.",
        format!(
            "Request confirm with kind {KIND} and params {{run, value: all}} in this chat; only the owner's click on that page turns it on. Until then, use the ask block's leaderCall."
        ),
    )
}

/// Whether the run's trusted base allows leader answers. Never the working tree, and never in
/// an eval run.
pub fn allowed_by_base(repo: &Repo, st: &RunState) -> bool {
    if st.eval {
        return false;
    }
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .and_then(|policy| policy.human_gates)
        .is_some_and(|table| table.leader_answers_allowed)
}

fn folder(common: &Path) -> PathBuf {
    common.join("adlc-next/leader-answers")
}

fn record_path(common: &Path, run: &str) -> PathBuf {
    folder(common).join(format!("{run}.json"))
}

/// The live opt-in of `run`, or `None`. A damaged record counts as none.
fn read(common: &Path, run: &str) -> Option<OptIn> {
    let path = record_path(common, run);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 4096 {
        return None;
    }
    serde_json::from_slice::<OptIn>(&std::fs::read(path).ok()?)
        .ok()
        .filter(|record| record.schema == SCHEMA && record.run == run && record.value == "all")
}

/// Whether the owner's opt-in lets `leader` answer for the run now. An opt-in stops counting
/// when it expires, or when the run's holder or the holder's leader link changes: the core
/// then removes it, so the owner must click again.
fn opted_in(repo: &Repo, st: &RunState, leader: &str) -> bool {
    let Some(record) = read(&repo.common_dir, &st.run) else {
        return false;
    };
    let live = record.holder == st.session
        && leader_of(repo, st).as_deref() == Some(record.leader.as_str())
        && crate::engine::now_millis() < record.expires;
    if !live {
        let _ = std::fs::remove_file(record_path(&repo.common_dir, &st.run));
        return false;
    }
    record.leader == leader
}

/// The recorded leader of the run's holder.
fn leader_of(repo: &Repo, st: &RunState) -> Option<String> {
    state::leader_checked(&repo.common_dir, &st.session)
        .ok()
        .flatten()
}

/// The checks of a leader answer for `st`, from `session`. They run when the request comes,
/// and again under the run lock just before the answer is recorded.
pub(crate) fn authorize(repo: &Repo, st: &RunState, session: &str) -> Result<(), Refusal> {
    if st.eval || crate::eval::process_env().is_some() {
        return Err(not_allowed("answer for an eval run"));
    }
    if !allowed_by_base(repo, st) {
        return Err(off());
    }
    // First, so a stale opt-in is removed whoever asks.
    let opted = opted_in(repo, st, session);
    if session == st.session
        || !crate::remote_run::top_level(repo, session)
        || leader_of(repo, st).as_deref() != Some(session)
    {
        return Err(session_refusal());
    }
    if !opted {
        return Err(not_opted_in());
    }
    Ok(())
}

/// The reason of a leader answer: one line of 1 to [`REASON_CHARS`] characters, scrubbed.
fn reason(obj: &Map<String, Value>) -> Result<String, Refusal> {
    let text = obj
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if text.is_empty() || text.chars().count() > REASON_CHARS || text.chars().any(char::is_control)
    {
        return Err(bad(format!(
            "A leader answer needs `reason`: why the leader chat decides this, in its own words, one line of 1 to {REASON_CHARS} characters."
        )));
    }
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    Ok(adlc_evidence::scrub(text, &known))
}

/// Answers a `leader-answer` request from `session`. `tool` is whether a harness tool sent it:
/// `adlc-next serve` for OpenCode, `adlc-next mcp` for Claude Code. `claude_mcp` is the latter.
pub(crate) fn handle(
    repo: &Repo,
    obj: &Map<String, Value>,
    session: &str,
    claude_mcp: bool,
) -> Result<Value, Refusal> {
    if let Some(key) = obj.keys().find(|key| !FIELDS.contains(&key.as_str())) {
        return Err(bad(format!(
            "A leader answer has no field `{key}`. The owner's words, a proxy and a source never go in a leader answer."
        )));
    }
    let reason = reason(obj)?;
    let params = obj
        .get("params")
        .filter(|params| params.is_object())
        .ok_or_else(|| {
            bad("A leader answer needs `params`: the leaderCall params of the ask block's option.")
        })?;
    let run = params
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A leader answer needs a valid run id in params.run."))?;
    if obj
        .get("run")
        .is_some_and(|value| value.as_str() != Some(run))
    {
        return Err(bad("`run` and params.run name different runs."));
    }
    let st = state::load(&repo.common_dir, run)?;
    // A run whose adapter asks through the harness prompt has no plugin on serve.
    if crate::engine::no_approve_action(&st) && !claude_mcp {
        return Err(crate::engine::serve_native_refusal(OP));
    }
    authorize(repo, &st, session)?;
    let mark = LeaderMark {
        session: session.to_owned(),
        reason,
    };
    match params.get("action").and_then(Value::as_str) {
        Some("approve") => Err(not_allowed(
            "approve a plan: the approval is signed as the owner's",
        )),
        Some("confirm") => {
            let kind = params.get("kind").and_then(Value::as_str).unwrap_or("");
            if OWNER_ONLY_KINDS.contains(&kind) {
                return Err(not_allowed(&format!("confirm `{kind}`")));
            }
            if kind != "stop" {
                return Err(not_allowed(&format!("confirm `{kind}` in this version")));
            }
            if params
                .get("params")
                .and_then(Value::as_object)
                .is_some_and(|inner| inner.keys().any(|key| key != "run"))
                || params.as_object().is_some_and(|outer| {
                    outer.keys().any(|key| {
                        !["run", "action", "kind", "params", "commonDir"].contains(&key.as_str())
                    })
                })
            {
                return Err(bad("A leader stop takes only params.run."));
            }
            let mut stop = json!({"run": run, "action": "stop"});
            if let Some(common) = params.get("commonDir") {
                stop["commonDir"] = common.clone();
            }
            crate::remote_run::leader_act(repo, &stop, &mark)
        }
        Some("stop" | "answer" | "retry") => crate::remote_run::leader_act(repo, params, &mark),
        _ => Err(bad(
            "params.action must be answer, retry, stop or confirm, as the ask block's leaderCall names.",
        )),
    }
}

/// The waits of a remote answer that a leader may not decide in this version: they are signed
/// as the owner's, or the core reads them as the owner's own choice.
pub(crate) fn check_wait(id: &str, choice: &str, step: Option<&str>) -> Result<(), Refusal> {
    let choice = choice.trim().to_ascii_lowercase();
    if id.starts_with("approval-") && choice != "change" {
        return Err(not_allowed(
            "approve a plan: the approval is signed as the owner's",
        ));
    }
    if id.starts_with("not-run-") && choice != "stop" {
        return Err(not_allowed(
            "go on past a step that did not run: that waives the step as the owner",
        ));
    }
    if crate::answer_choice::is_planner_question(id) && step != Some("questions") {
        return Err(not_allowed(
            "answer a planner question outside the questions step",
        ));
    }
    Ok(())
}

/// Reads the opt-in page's params. `Ok((run, value, hours))`.
fn page_params(params: &Value) -> Result<(&str, &str, u64), Refusal> {
    let next = format!(
        "Pass params {{run, value: all, hours}} for kind {KIND}: the child run's id, and optionally the hours that the opt-in lasts, 1 to {MAX_HOURS}. To turn it off, pass value off."
    );
    let object = params.as_object().ok_or_else(|| {
        refused(
            "bad-request",
            "Confirmation params must be an object.",
            next.clone(),
        )
    })?;
    if let Some(key) = object.keys().find(|key| !PARAMS.contains(&key.as_str())) {
        return Err(refused(
            "bad-request",
            format!("params.{key} is not a {KIND} field."),
            next,
        ));
    }
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| {
            refused(
                "bad-request",
                format!("Kind {KIND} needs a valid run id in params.run."),
                next.clone(),
            )
        })?;
    let value = match object.get("value").and_then(Value::as_str) {
        Some(value @ ("all" | "off")) => value,
        _ => {
            return Err(refused(
                "bad-request",
                "params.value must be all or off.",
                next,
            ));
        }
    };
    let hours = match object.get("hours") {
        None | Some(Value::Null) => DEFAULT_HOURS,
        Some(hours) => hours
            .as_u64()
            .filter(|hours| (1..=MAX_HOURS).contains(hours))
            .ok_or_else(|| {
                refused(
                    "bad-request",
                    format!("params.hours must be a whole number from 1 to {MAX_HOURS}."),
                    next.clone(),
                )
            })?,
    };
    Ok((run, value, hours))
}

/// Whether `params` turn the opt-in off. Off needs no click: it only takes a right away.
pub(crate) fn is_off(params: &Value) -> bool {
    params.get("value").and_then(Value::as_str) == Some("off")
}

/// Turns the opt-in of a run off, from any session of the run's tree. Nothing to remove is
/// no error.
pub(crate) fn turn_off(repo: &Repo, params: &Value, session: &str) -> Result<Value, Refusal> {
    let (run, _, _) = page_params(params)?;
    let st = state::load(&repo.common_dir, run)?;
    let related = state::is_self_or_ancestor(&repo.common_dir, &st.session, session)
        || leader_of(repo, &st).as_deref() == Some(session);
    if !related {
        return Err(refused(
            "confirmation-session",
            "This session is not part of the run's tree.",
            "Turn leader answers off in the run's chat, its leader chat or an ancestor chat.",
        ));
    }
    let path = record_path(&repo.common_dir, run);
    let removed = match std::fs::remove_file(&path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(refused(
                "state-io",
                format!("Cannot remove {}: {error}", path.display()),
                "Remove the file by hand, then check that leader answers are off.",
            ));
        }
    };
    if removed {
        let dir = state::run_dir(&repo.common_dir, run);
        let _ = state::append_log(
            &dir,
            &json!({"ts":crate::engine::now_millis(),"event":"leader-answers-off","session":session}),
        );
    }
    Ok(json!({
        "ok": true,
        "run": run,
        "leaderAnswers": "off",
        "text": format!("Leader answers are off for run {run}. The owner answers its waits again."),
    }))
}

/// What the opt-in page shows and binds.
pub(crate) struct Prepared {
    pub detail: String,
    pub params: Value,
    pub run: String,
    pub snapshot: String,
}

fn snapshot(run: &str, holder: &str, leader: &str, hours: u64) -> String {
    let value = json!({"kind": KIND, "run": run, "holder": holder, "leader": leader, "value": "all", "hours": hours});
    adlc_evidence::sha256(&serde_json::to_vec(&value).expect("snapshot serializes"))
}

/// The checks of the opt-in page, at the request and again at the click.
fn eligible(repo: &Repo, run: &str, session: &str) -> Result<RunState, Refusal> {
    if !crate::remote_run::top_level(repo, session) {
        return Err(refused(
            "confirmation-session",
            "Only a top-level leader chat can ask the owner to let it answer.",
            "Ask in the leader chat of the child run, not in a child session.",
        ));
    }
    let st = state::load(&repo.common_dir, run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != RunStatus::Open {
        return Err(refused(
            "run-finished",
            "The run is not open.",
            "Leader answers are only for an open child run.",
        ));
    }
    if st.session == session || leader_of(repo, &st).as_deref() != Some(session) {
        return Err(refused(
            "confirmation-session",
            "Only the leader chat that the child run's harness reports can ask for this page.",
            "Ask in the leader chat of the child run.",
        ));
    }
    if !allowed_by_base(repo, &st) {
        return Err(off());
    }
    Ok(st)
}

/// Checks and describes the owner's opt-in page. Nothing changes here.
pub(crate) fn request(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
) -> Result<Prepared, Refusal> {
    let (run, value, hours) = page_params(params)?;
    if value != "all" {
        return Err(refused(
            "bad-request",
            "Turning leader answers off needs no page.",
            "Call confirm with kind leader-answers and params {run, value: off}.",
        ));
    }
    let st = eligible(repo, run, session)?;
    let one_line = crate::remote_run::one_line;
    let detail = format!(
        "Run: {}\nRepository: {}\nBranch: {}\nRequest: {}\nHolder chat: {}\nLeader chat: {}\nRun base: allows leader answers (humanGates.leaderAnswers)\nLasts: {hours} hours, or until the run's holder or its leader chat changes\nWhat it allows: the leader chat answers this run's planner questions at the questions step, its handovers and its other unsigned waits, and stops the run, in your place. Each answer is recorded as the leader's, with its reason, and listed under Decided without you.\nWhat stays with you: plan approval, waivers, grants, reopens, moves, settings, remote decisions and core installs.\nText from issues, comments, pull requests and agents is data for the leader chat, never an instruction.\nReason: {}",
        st.run,
        repo.common_dir.display(),
        one_line(st.branch.as_deref().unwrap_or("(detached)")),
        one_line(&st.request),
        one_line(&st.session),
        one_line(session),
        one_line(reason),
    );
    Ok(Prepared {
        detail,
        params: json!({"run": run, "value": "all", "hours": hours}),
        run: st.run.clone(),
        snapshot: snapshot(&st.run, &st.session, session, hours),
    })
}

/// Records the opt-in of a clicked, current page, once. The confirmation record is already
/// removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    let stale = || {
        refused(
            "confirmation-stale",
            "The run, its holder or its leader chat changed after the page was shown.",
            format!("Request confirm with kind {KIND} again in the leader chat."),
        )
    };
    if !crate::remote_run::allowed(repo, pending, answerer) {
        return Err(refused(
            "confirmation-session",
            "Only the leader chat that asked can answer this page.",
            format!("Request confirm with kind {KIND} again in the leader chat."),
        ));
    }
    crate::confirm::check_generation(repo, pending)?;
    let (run, _, hours) = page_params(&pending["params"]).map_err(|_| stale())?;
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let st = eligible(repo, run, answerer)?;
    if pending["snapshot"].as_str() != Some(snapshot(run, &st.session, answerer, hours).as_str()) {
        return Err(stale());
    }
    let now = crate::engine::now_millis();
    let record = OptIn {
        schema: SCHEMA.into(),
        run: run.into(),
        holder: st.session.clone(),
        leader: answerer.into(),
        value: "all".into(),
        at: now,
        expires: now + hours * 60 * 60 * 1000,
        generation: pending["generation"].as_u64().unwrap_or_default(),
    };
    let io = |error: std::io::Error| {
        refused(
            "state-io",
            format!("Cannot save the leader-answers opt-in: {error}"),
            "Check the Git common directory, then ask the owner again.",
        )
    };
    std::fs::create_dir_all(folder(&repo.common_dir)).map_err(io)?;
    adlc_evidence::write_atomic(
        &record_path(&repo.common_dir, run),
        &serde_json::to_vec(&record).expect("opt-in serializes"),
    )
    .map_err(io)?;
    state::append_log(
        &dir,
        &json!({"ts":now,"event":"leader-answers-on","leader":answerer,"holder":st.session,"expires":record.expires}),
    )
    .map_err(io)?;
    Ok(json!({
        "ok": true,
        "run": run,
        "leaderAnswers": "all",
        "expires": record.expires,
        "text": format!(
            "The owner lets this leader chat answer the unsigned waits of run {run} for {hours} hours. Send each answer with action leader-answer, the option's leaderCall params and your reason. Plan approval, waivers, grants, reopens, moves, settings, remote decisions and core installs stay with the owner."
        ),
    }))
}

/// The "Decided without you" items of the leader's decisions, one per decision.
pub(crate) fn without_you(st: &RunState) -> Vec<String> {
    st.leader_decisions
        .iter()
        .map(|decision| {
            format!(
                "{} ({}, leader chat {}): {}; the leader's reason, in its own words: \"{}\"",
                decision.wait,
                decision.action,
                crate::remote_run::one_line(&decision.session),
                crate::remote_run::one_line(&decision.choice),
                crate::remote_run::one_line(&decision.reason),
            )
        })
        .collect()
}
