//! A signed remote decision from chat: confirm kind `remote-decision` (contract §7.2, "Remote
//! decisions from chat").
//!
//! The owner signs the same decision that `<verb> --remote` signs in their terminal, on the
//! core's page in a top-level chat of their own clone. The request builds the text that the
//! terminal command shows. The click builds it again, signs only when it is the same text with the
//! same key, and pushes the decision as the command does.
use crate::{
    git::Repo,
    refusal::Refusal,
    remote_decision::{self, Request},
};
use adlc_signals::remote::{self, Action};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "remote-decision";
pub(crate) const YES: &str = "Yes, sign this decision";
pub(crate) const NO: &str = "Do not sign";
const BOUND: &str = "What the click does (checked again before it signs):";
/// The characters of the agent's reason that the page shows.
const REASON: usize = 300;

/// The fields of a request, apart from `action` and `run`, and the actions that take each.
const FIELDS: [(&str, &[Action]); 12] = [
    ("branch", &[Action::Approve]),
    ("items", &[Action::Reopen]),
    ("head", &[Action::Reopen]),
    ("question", &[Action::Answer]),
    ("generation", &[Action::Answer]),
    ("answers", &[Action::Answer]),
    ("answer", &[Action::Answer]),
    ("tag", &[Action::UpdateCore]),
    ("target", &[Action::UpdateCore]),
    ("downgrade", &[Action::UpdateCore]),
    ("routes", &[Action::Repin]),
    ("addresses", &[Action::Repin]),
];

/// The fields that each action needs.
fn required(action: Action) -> &'static [&'static str] {
    match action {
        Action::Approve => &["branch"],
        Action::Reopen => &["items"],
        Action::Answer => &["question", "generation", "answers", "answer"],
        Action::UpdateCore => &["tag", "target"],
        Action::Repin => &["routes", "addresses"],
        Action::Stop | Action::Archive | Action::Delegate | Action::Countersign => &[],
    }
}

fn bad(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "bad-request",
        message,
        "Pass params.action (approve, stop, archive, reopen, answer, update-core, delegate, countersign or repin), params.run and the fields of that action, as the packet's approveElsewhere, answerElsewhere, delegateElsewhere or updateElsewhere names them.",
    )
}

fn stale() -> Refusal {
    Refusal::new(
        "confirmation-stale",
        "The decision, its run or the signing key changed after the page was shown, so nothing was signed.",
        "Request a new confirmation with kind remote-decision.",
    )
}

fn session_refusal() -> Refusal {
    Refusal::new(
        "confirmation-session",
        "Only a top-level chat can request or confirm a signed remote decision, and only the chat that requested it can confirm it.",
        "Request the confirmation in a top-level chat and answer its page there.",
    )
}

/// A checked request, in the canonical form that the page binds.
pub fn parse(params: &Value) -> Result<Value, Refusal> {
    let object = params
        .as_object()
        .ok_or_else(|| bad("Confirmation params must be an object."))?;
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .and_then(Action::parse)
        .ok_or_else(|| bad("params.action is not a remote decision action."))?;
    let run = object
        .get("run")
        .and_then(Value::as_str)
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| bad("A remote decision needs a valid run id in params.run."))?;
    let mut parsed = json!({"action": action.as_str(), "run": run});
    for (key, value) in object {
        if matches!(key.as_str(), "action" | "run") {
            continue;
        }
        let Some((_, actions)) = FIELDS.iter().find(|(name, _)| name == key) else {
            return Err(bad(format!("params.{key} is not a remote decision field.")));
        };
        if !actions.contains(&action) {
            return Err(bad(format!(
                "params.{key} is not a field of the action {}.",
                action.as_str()
            )));
        }
        // Each value must have the shape that the terminal command takes, so that a fallback
        // command built from it holds no shell syntax and no option.
        let list = |valid: fn(&str) -> bool| {
            value.as_array().is_some_and(|list| {
                !list.is_empty() && list.iter().all(|item| item.as_str().is_some_and(valid))
            })
        };
        let text = |valid: fn(&str) -> bool| value.as_str().is_some_and(valid);
        let ok = match key.as_str() {
            "branch" => text(remote_decision::plain_branch),
            "items" => list(remote::item_id),
            "head" => text(adlc_evidence::object_id),
            "addresses" => list(remote::proxy_address),
            "question" => text(remote::handover_question),
            "generation" => text(remote::generation),
            "answers" => value
                .as_u64()
                .is_some_and(|count| count <= remote::MAX_ANSWERS),
            "answer" => text(|answer| remote::ANSWERS.contains(&answer)),
            "tag" => text(remote::release_tag),
            "target" => text(|target| remote::TARGETS.contains(&target)),
            "routes" => text(|routes| remote::repin_question(routes).is_some()),
            "downgrade" => value.is_boolean(),
            _ => false,
        };
        // A list holds distinct entries within the limit of the decision file: 20 items, or one
        // address for each of the four proxy variables.
        let distinct = |limit: usize, part: fn(&str) -> &str| {
            value.as_array().is_none_or(|list| {
                let names: std::collections::BTreeSet<&str> =
                    list.iter().filter_map(Value::as_str).map(part).collect();
                list.len() <= limit && names.len() == list.len()
            })
        };
        let ok = ok
            && match key.as_str() {
                "items" => distinct(remote::MAX_ITEMS, |item| item),
                "addresses" => distinct(4, |entry| entry.split('=').next().unwrap_or(entry)),
                _ => true,
            };
        if !ok {
            return Err(bad(format!("params.{key} has the wrong shape.")));
        }
        // `downgrade: false` is the default, so the canonical form leaves it out.
        if key == "downgrade" && value == &json!(false) {
            continue;
        }
        parsed[key] = value.clone();
    }
    if let Some(missing) = required(action)
        .iter()
        .find(|key| parsed.get(**key).is_none())
    {
        return Err(bad(format!(
            "The action {} needs params.{missing}.",
            action.as_str()
        )));
    }
    Ok(parsed)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// Builds the decision from the canonical request, as the terminal command would.
fn prepare(repo: &Repo, parsed: &Value) -> Result<remote_decision::Prepared, Refusal> {
    let action = parsed["action"]
        .as_str()
        .and_then(Action::parse)
        .ok_or_else(stale)?;
    let items = strings(&parsed["items"]);
    let addresses = strings(&parsed["addresses"]);
    let request = Request {
        action,
        run: parsed["run"].as_str().ok_or_else(stale)?,
        branch: parsed["branch"].as_str(),
        key: None,
        items: &items,
        head: parsed["head"].as_str(),
        question: parsed["question"].as_str(),
        generation: parsed["generation"].as_str(),
        answers: parsed["answers"].as_u64(),
        answer: parsed["answer"].as_str(),
        tag: parsed["tag"].as_str(),
        target: parsed["target"].as_str(),
        downgrade: parsed["downgrade"].as_bool() == Some(true),
        routes: parsed["routes"].as_str(),
        addresses: &addresses,
    };
    remote_decision::prepare(&repo.top, &request)
}

/// The command that signs the same decision in the owner's terminal: the last fallback. `parse`
/// has checked every value, and each is quoted for the shell too.
fn command(parsed: &Value) -> String {
    let quote = adlc_paths::quote::shell_quote;
    let run = parsed["run"].as_str().unwrap_or_default();
    let list = |key: &str| {
        strings(&parsed[key])
            .iter()
            .map(|item| quote(item))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let field = |key: &str| quote(parsed[key].as_str().unwrap_or_default());
    match parsed["action"].as_str().unwrap_or_default() {
        "approve" => format!("adlc-next approve --remote {} --run {run}", field("branch")),
        "reopen" => match parsed["head"].as_str() {
            Some(head) => format!(
                "adlc-next reopen --remote --run {run} --head {head} {}",
                list("items")
            ),
            None => format!("adlc-next reopen --remote --run {run} {}", list("items")),
        },
        "answer" => format!(
            "adlc-next answer --remote --run {run} --generation {} --answers {} {} {}",
            field("generation"),
            parsed["answers"],
            field("question"),
            field("answer")
        ),
        "update-core" => format!(
            "adlc-next update --remote --run {run} --target {} {}{}",
            field("target"),
            field("tag"),
            if parsed["downgrade"] == json!(true) {
                " --downgrade"
            } else {
                ""
            }
        ),
        "repin" => format!(
            "adlc-next repin --remote --run {run} --routes {}{}",
            field("routes"),
            strings(&parsed["addresses"])
                .iter()
                .map(|address| format!(" --address {}", quote(address)))
                .collect::<String>()
        ),
        action => format!("adlc-next {action} --remote --run {run}"),
    }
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

/// Checks a request and builds its page. Nothing is signed.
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
    let fallback = command(&parsed);
    let key_refusal = |reason: String| {
        Refusal::new(
            "remote-key",
            reason,
            format!(
                "Set git's user.signingkey to an SSH key whose public key is in humanGates.grantKeys, with gpg.format ssh, and load a key with a passphrase into an SSH agent. Then request the page again. Otherwise the owner runs `{fallback} --key <path>` in their own terminal."
            ),
        )
    };
    if remote_decision::signing_key(&repo.top, None).is_none() {
        return Err(key_refusal(
            "No SSH key to sign with: git's user.signingkey is not an SSH key file.".into(),
        ));
    }
    let prepared = prepare(repo, &parsed).map_err(|mut refusal| {
        refusal.next = format!(
            "{} Otherwise the owner runs `{fallback}` in their own terminal.",
            refusal.next
        );
        refusal
    })?;
    // A key that the run base does not list signs a decision that the run refuses, so the page
    // is not shown at all.
    let public = prepared.listed_key().map_err(key_refusal)?;
    // A click cannot answer a passphrase prompt, so such a key must be in an SSH agent.
    if !prepared.signs_without_prompt(&public) {
        return Err(key_refusal(format!(
            "The signing key {} has a passphrase, and no SSH agent holds it, so a click cannot sign with it.",
            prepared.key.display()
        )));
    }
    let cut: String = reason.chars().take(REASON).collect();
    let mut shown_reason = crate::remote_run::one_line(&cut);
    if reason.chars().count() > REASON {
        shown_reason.push('…');
    }
    let detail = format!(
        "{BOUND}\nSign this {} decision with your SSH key {} ({public}), and push it to origin, as the terminal command would.\nThe key may ask for a touch. A key with a passphrase needs an SSH agent that holds it.\n\n{}\n\nAgent's reason (unverified): {shown_reason}",
        parsed["action"].as_str().unwrap_or_default(),
        crate::remote_run::one_line(&prepared.key.display().to_string()),
        prepared.text,
    );
    let params = json!({
        "request": parsed,
        "text": prepared.text,
        "key": prepared.key.to_string_lossy(),
        "public": public,
    });
    Ok(Prepared {
        detail,
        snapshot: digest(&params),
        params,
    })
}

/// Only the requesting top-level chat may answer its own page.
pub(crate) fn allowed(repo: &Repo, pending: &Value, answerer: &str) -> bool {
    crate::remote_run::allowed(repo, pending, answerer)
}

/// Signs the decision of a clicked, current page, once. The confirmation record is already
/// removed.
pub(crate) fn confirmed(repo: &Repo, pending: &Value, answerer: &str) -> Result<Value, Refusal> {
    if crate::eval::process_env().is_some() {
        return Err(crate::approve::eval_refusal());
    }
    crate::confirm::away_off()?;
    if !allowed(repo, pending, answerer) {
        return Err(session_refusal());
    }
    crate::confirm::check_generation(repo, pending)?;
    let params = &pending["params"];
    if pending["snapshot"].as_str() != Some(digest(params).as_str()) {
        return Err(stale());
    }
    let parsed = parse(&params["request"]).map_err(|_| stale())?;
    if parsed != params["request"] {
        return Err(stale());
    }
    let prepared = prepare(repo, &parsed)?;
    if prepared.text != params["text"].as_str().unwrap_or_default()
        || prepared.key.to_string_lossy() != params["key"].as_str().unwrap_or_default()
    {
        return Err(stale());
    }
    // The key must be the one that the page showed: its public half, not only its path.
    if prepared.listed_key().ok().as_deref() != params["public"].as_str() {
        return Err(stale());
    }
    // The checks above can take a while, so the page must still be the current one.
    crate::confirm::check_generation(repo, pending)?;
    let mut reply = remote_decision::sign(prepared)?;
    reply["kind"] = json!(KIND);
    reply["text"] = json!(format!(
        "The owner signed the {} decision {} for run {} and pushed it to origin. {}",
        parsed["action"].as_str().unwrap_or_default(),
        reply["decision"].as_str().unwrap_or_default(),
        parsed["run"].as_str().unwrap_or_default(),
        reply["next"].as_str().unwrap_or_default()
    ));
    Ok(reply)
}
