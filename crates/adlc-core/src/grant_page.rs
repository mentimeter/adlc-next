//! A run grant from chat: confirm kind `grant` (contract §7.2, "Run grants from chat").
//!
//! The owner signs the same terminal grant that `adlc-next grant` signs, on the core's page in
//! a top-level chat. The page binds the repository, the gates, the duration, the standing flag
//! and the personal level. The click builds the grant again, signs it only when those are the
//! same, and records the source `chat`.
use crate::{git::Repo, refusal::Refusal, state};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "grant";
pub(crate) const YES: &str = "Yes, sign this grant";
pub(crate) const NO: &str = "Do not grant";
const BOUND: &str = "What the click does (checked again before it signs):";
const PARAMS: [&str; 3] = ["scope", "expires", "standing"];
const REASON: usize = 300;

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.scope (human gate names separated by commas, or all), params.expires (hours or days, such as 8h or 7d, at most 30d) and, for a standing grant, params.standing true.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "confirmation-stale",
        "The grant, the repository or the personal level changed after the page was shown, so nothing was signed.",
        "Request a new confirmation with kind grant.",
    )
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat that holds no open run can request or confirm a grant, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat without an open run and answer its page there.",
    )
}

/// A checked request, in the canonical form that the page binds.
pub fn parse(params: &Value) -> Result<Value, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    if let Some(key) = object.keys().find(|key| !PARAMS.contains(&key.as_str())) {
        return Err(bad(format!("params.{key} is not a grant field.")));
    }
    let scope = object
        .get("scope")
        .and_then(Value::as_str)
        .filter(|scope| !scope.trim().is_empty() && scope.len() <= 2000)
        .ok_or_else(|| bad("A grant needs params.scope."))?;
    let expires = object
        .get("expires")
        .and_then(Value::as_str)
        .filter(|expires| {
            expires.len() >= 2
                && expires.ends_with(['h', 'd'])
                && expires[..expires.len() - 1]
                    .bytes()
                    .all(|b| b.is_ascii_digit())
        })
        .ok_or_else(|| bad("A grant needs params.expires as hours or days, such as 8h or 7d."))?;
    let standing = match object.get("standing") {
        None => false,
        Some(Value::Bool(standing)) => *standing,
        Some(_) => return Err(bad("params.standing is true or false.")),
    };
    Ok(json!({"scope": scope, "expires": expires, "standing": standing}))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn plan(repo: &Repo, parsed: &Value) -> Result<crate::grant::Planned, Refusal> {
    crate::grant::plan(
        &repo.top,
        parsed["scope"].as_str().unwrap_or_default(),
        parsed["expires"].as_str().unwrap_or_default(),
        parsed["standing"] == json!(true),
        now(),
    )
    .map_err(|refusal| {
        if refusal.code == "usage" {
            bad(refusal.message.replace("--expires", "params.expires"))
        } else {
            refusal
        }
    })
}

/// How the grant is signed: `git`, the person's git signer, or `unsigned` where the repository
/// sets `signing.mode` to `unsigned`, as for `adlc-next grant`.
fn signer(repo: &Repo) -> Result<&'static str, Refusal> {
    Ok(match crate::signing::load(&repo.top)?.signer {
        adlc_evidence::Signer::Unsigned => "unsigned",
        _ => "git",
    })
}

/// What the click must find again: the grant's content apart from its times, and its signer.
fn bound(repo: &Repo, parsed: &Value, planned: &crate::grant::Planned) -> Result<Value, Refusal> {
    Ok(json!({
        "request": parsed,
        "repository": planned.grant.repository,
        "scope": planned.grant.scope,
        "personalLevel": planned.level.map(|level| level.as_str()),
        "signer": signer(repo)?,
    }))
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

/// The session holds no open run: a grant is for runs that start later.
fn holds_no_run(repo: &Repo, session: &str) -> bool {
    state::find_open_runs_of_except(&repo.common_dir, session, None).is_empty()
}

/// Checks a request and builds its page. Nothing is signed.
pub(crate) fn request(
    repo: &Repo,
    params: &Value,
    reason: &str,
    session: &str,
) -> Result<Prepared, Refusal> {
    let parsed = parse(params)?;
    if !crate::remote_run::top_level(repo, session) || !holds_no_run(repo, session) {
        return Err(session_refusal());
    }
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    let planned = plan(repo, &parsed)?;
    let all: Vec<String> = adlc_signals::gates::gate_names()
        .into_iter()
        .filter(|gate| gate != adlc_signals::gates::POLICY_CHANGE)
        .collect();
    let gates = if planned.grant.scope == all {
        format!(
            "every human gate except policyChange ({})",
            planned.grant.scope.join(", ")
        )
    } else {
        planned.grant.scope.join(", ")
    };
    let kind = match planned.level {
        _ if parsed["standing"] != json!(true) => {
            "One run at a time: a run uses it when it starts with start --grant and the grant's id."
                .to_string()
        }
        Some(level) => format!(
            "Standing: every later start in this clone uses it until it expires, and it carries your personal level {}, which can raise a gate to grant.",
            level.as_str()
        ),
        None => "Standing: every later start in this clone uses it until it expires.".to_string(),
    };
    let params = bound(repo, &parsed, &planned)?;
    let signed = if params["signer"] == "unsigned" {
        "The core writes the grant without a signature, because this repository sets signing.mode to unsigned, with the source chat."
    } else {
        "The core signs the grant with your git signer, with the source chat."
    };
    let cut: String = reason.chars().take(REASON).collect();
    let mut shown_reason = crate::remote_run::one_line(&cut);
    if reason.chars().count() > REASON {
        shown_reason.push('…');
    }
    let detail = format!(
        "{BOUND}\nSign a run grant for {}.\nGates: {gates}\nLasts: {} from the click, until about {}.\n{kind}\nA run that holds the grant settles these gates by the rules and the model approver, without asking you. A gate that the repository keeps at person stays with you, and policyChange never moves.\n{signed}\n\nAgent's reason (unverified): {shown_reason}",
        crate::remote_run::one_line(&planned.grant.repository),
        parsed["expires"].as_str().unwrap_or_default(),
        planned.grant.expires,
    );
    Ok(Prepared {
        detail,
        snapshot: digest(&params),
        params,
    })
}

/// Signs the grant of a clicked, current page, once. The confirmation record is already
/// removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    crate::confirm::away_off()?;
    if !crate::remote_run::allowed(repo, pending, answerer) || !holds_no_run(repo, answerer) {
        return Err(session_refusal());
    }
    crate::confirm::check_generation(repo, pending)?;
    let params = &pending["params"];
    if pending["snapshot"].as_str() != Some(digest(params).as_str()) {
        return Err(stale());
    }
    let parsed = parse(&params["request"]).map_err(|_| stale())?;
    let planned = plan(repo, &parsed)?;
    if bound(repo, &parsed, &planned)? != *params {
        return Err(stale());
    }
    let mut reply = crate::grant::sign(
        planned,
        parsed["standing"] == json!(true),
        adlc_evidence::ApprovalSource::Chat,
    )?;
    reply["kind"] = json!(KIND);
    reply["text"] = json!(format!(
        "The owner signed grant {}. {}",
        reply["grant"].as_str().unwrap_or_default(),
        reply["next"].as_str().unwrap_or_default()
    ));
    Ok(reply)
}
