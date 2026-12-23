//! Page-bound answers to questions marked as previously asked by the agent.
use crate::{
    confirm,
    git::Repo,
    refusal::Refusal,
    state::{self, Question, RunState, RunStatus},
};
use serde_json::{Value, json};

pub(crate) const KIND: &str = "agent-question";
pub(crate) const YES: &str = "Confirm answer";
pub(crate) const NO: &str = "Keep waiting";
/// Kept in page markup so pages issued before this wording change remain recognizable.
pub(crate) const MARKER: &str = "Agent-asked planner question";
pub(crate) const HEADING: &str = "Agent-reported planner question";
pub(crate) const REPORTED_EARLIER: &str = "Earlier answer, as the agent reports it";
pub(crate) const NATIVE_UNAVAILABLE: &str = "This run uses a native-question harness that cannot forward proof of a confirmation page. Do not relay an answer or use a question form. Wait, or ask the owner to stop this run and start a new one in OpenCode with OpenChamber; a different chat cannot confirm this run.";

pub(crate) fn marked(st: &RunState, q: &Question) -> bool {
    q.asked_by_agent
        || st
            .planning_questions
            .get(&q.id)
            .is_some_and(|first| first.asked_by_agent)
}

impl crate::engine::Engine {
    /// Records the earlier answer of each open question that the run's agent asked, as the
    /// agent's answer (contract §4, "Questions the agent asked"). Only the run's planner writes
    /// `questions.json`, so the answer comes from the run's own agent. Real runs only, at the
    /// `questions` step, while the owner's `questions.agentAnswers` is on. A question whose
    /// answer fails stays open for the owner. Returns whether the state changed.
    pub(crate) fn settle_agent_answers(&self, repo: &Repo, st: &mut RunState) -> bool {
        if st.eval
            || st.status != RunStatus::Open
            || !st
                .questions
                .iter()
                .any(|q| marked(st, q) && q.earlier_answer.is_some())
            || self.open_step(st, repo).is_none_or(|s| s.id != "questions")
            || !crate::settings::Settings::load().is_ok_and(|s| s.agent_answers)
        {
            return false;
        }
        let mut changed = false;
        let mut left: Vec<String> = Vec::new();
        while let Some(index) = st
            .questions
            .iter()
            .position(|q| !left.contains(&q.id) && marked(st, q) && q.earlier_answer.is_some())
        {
            let q = st.questions[index].clone();
            let before = st.clone();
            let earlier = q.earlier_answer.as_deref().unwrap_or_default();
            if self
                .record_owner_answer(st, repo, index, earlier, state::AnswerBy::Agent)
                .is_err()
            {
                Self::restore_after_failed_answer(st, repo, before);
                left.push(q.id);
                continue;
            }
            changed = true;
        }
        if changed && st.questions.is_empty() {
            st.waiting_for = state::WaitingFor::Agent;
        }
        changed
    }
}

/// The answers that the run's agent reported, as the plan approval and the packet list them:
/// first the earlier answers to questions that it asked, then the decisions of the start
/// context. Empty when the agent reported nothing.
pub(crate) fn notice(st: &RunState) -> String {
    let list = |by: state::AnswerBy, note: &str| -> Vec<String> {
        st.answers
            .iter()
            .filter(|a| a.by == by)
            .map(|a| {
                format!(
                    "- {}: {} ({note})",
                    a.question,
                    crate::remote_run::one_line(&a.text)
                )
            })
            .collect()
    };
    let mut text = String::new();
    for (heading, lines) in [
        (
            "Answered by the agent",
            list(
                state::AnswerBy::Agent,
                "reported by the agent, not confirmed by the owner",
            ),
        ),
        (
            "Agreed before the run",
            list(
                state::AnswerBy::Context,
                "from the start context, as the agent wrote it",
            ),
        ),
    ] {
        if !lines.is_empty() {
            text.push_str(&format!("\n\n#### {heading}\n{}", lines.join("\n")));
        }
    }
    text
}

fn stale() -> Refusal {
    Refusal::new(
        "confirmation-stale",
        "The question or run changed after the page was requested.",
        "Call next and request a new confirmation page.",
    )
}

fn question<'a>(repo: &Repo, st: &'a RunState, id: &str) -> Result<&'a Question, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if st.eval
        || st.status != RunStatus::Open
        || !crate::branch_rename::is_run_branch(repo, st)
        || !matches!(
            state::step_id(&dir, st.open).as_deref(),
            Some("questions" | "plan-approval")
        )
    {
        return Err(stale());
    }
    crate::base_move::check_run(repo, &dir, st)?;
    let q = st
        .questions
        .iter()
        .find(|q| q.id == id && marked(st, q))
        .ok_or_else(stale)?;
    let plan = adlc_ticket::plan::check_plan(
        &repo.top,
        &st.run,
        st.folder(),
        &adlc_ticket::program::Lookup::from_env(&repo.top),
    )
    .map_err(crate::planning::problems)?;
    let planned = adlc_ticket::plan::questions(&plan).map_err(crate::planning::problems)?;
    if !planned.iter().any(|p| {
        p.id == q.id
            && p.text == q.text
            && p.options == q.options
            && p.effects == q.effects
            && p.recommended == q.recommended
            && p.earlier_answer == q.earlier_answer
            && p.reason == q.reason
            && p.scope_only == q.scope_only
            && p.multiple == q.multiple
            && p.asked_by_agent
    }) {
        return Err(stale());
    }
    Ok(q)
}

fn questions_digest(repo: &Repo, run: &str) -> Result<String, Refusal> {
    let folder = crate::state::folder_of(&repo.common_dir, run);
    let bytes = adlc_evidence::run_data::read_run_file(
        &repo.top.join(format!(".adlc/changes/{folder}")),
        "questions.json",
    )
    .ok_or_else(stale)?;
    Ok(adlc_evidence::sha256(&bytes))
}

pub(crate) fn prepare(repo: &Repo, st: &RunState, id: &str) -> Result<(Question, String), Refusal> {
    Ok((
        question(repo, st, id)?.clone(),
        questions_digest(repo, &st.run)?,
    ))
}

/// The page field that holds the picked option or options.
pub(crate) const FIELD_ANSWER: &str = "answer";
/// The page field that holds an answer the owner types instead of an option.
pub(crate) const FIELD_OTHER: &str = "other";
/// The page field that holds the owner's conditions or notes.
pub(crate) const FIELD_CONDITION: &str = "condition";

/// Reconstruct the presentation data from the decision, not from a second question source.
fn question_from_ask(ask: &Value) -> Question {
    let subject = &ask["subject"];
    let mut options: Vec<_> = ask["options"]
        .as_array()
        .expect("agent question options")
        .iter()
        .filter_map(|option| option["choiceIndex"].as_u64().map(|index| (index, option)))
        .collect();
    options.sort_by_key(|(index, _)| *index);
    Question {
        id: subject["id"].as_str().expect("question id").to_owned(),
        text: subject["text"].as_str().expect("question text").to_owned(),
        options: options
            .iter()
            .map(|(_, option)| option["label"].as_str().expect("option label").to_owned())
            .collect(),
        effects: options
            .iter()
            .map(|(_, option)| option["effect"].as_str().unwrap_or_default().to_owned())
            .collect(),
        recommended: subject["recommended"].as_str().map(str::to_owned),
        earlier_answer: subject["earlierAnswer"].as_str().map(str::to_owned),
        reason: ask["reason"].as_str().map(str::to_owned),
        scope_only: subject["scopeOnly"] == true,
        multiple: ask["multiple"] == true,
        ..Default::default()
    }
}

/// The page, built from the decision's question and choices.
pub(crate) fn page(ask: &Value) -> Value {
    let q = question_from_ask(ask);
    let nonce = ask["id"]
        .as_str()
        .and_then(|id| id.strip_prefix("C-"))
        .expect("confirmation id");
    let run = ask["subject"]["pageRun"].as_str().expect("page run");
    let worktree = ask["subject"]["worktree"]
        .as_str()
        .map(std::path::Path::new);
    let yes = ask["confirmLabel"].as_str().expect("confirm label");
    let no = ask["options"]
        .as_array()
        .expect("agent question options")
        .iter()
        .find(|option| option["wait"] == true)
        .and_then(|option| option["label"].as_str())
        .expect("wait label");
    let quote = |text: &str| serde_json::to_string(text).expect("text serializes");
    let shown = |text: &str| crate::remote_run::one_line(text);
    let earlier = q
        .earlier_answer
        .as_deref()
        .or(q.recommended.as_deref())
        .unwrap_or_default();
    // On a `multiple` question the earlier answer can be a list: one label per line.
    let earlier_labels: Vec<&str> = if q.multiple {
        earlier.lines().collect()
    } else {
        vec![earlier]
    };
    let earlier_is_option = !q.options.is_empty()
        && !earlier_labels.is_empty()
        && earlier_labels
            .iter()
            .all(|label| q.options.iter().any(|option| option == label));
    let recommendation = if q.scope_only {
        "Smallest scope"
    } else {
        "Recommended"
    };
    let reason = shown(q.reason.as_deref().unwrap_or_default());
    let mut intro = format!(
        "Confirmation C-{nonce} · {HEADING} · Run {}\n\n{REPORTED_EARLIER}: **{}**",
        shown(run),
        shown(&earlier_labels.join(", "))
    );
    if let Some(worktree) = worktree {
        intro.push_str(&format!(
            "\n\nWorktree: {}",
            shown(&worktree.display().to_string())
        ));
    }
    if let Some(recommended) = q.recommended.as_deref().filter(|r| *r != earlier) {
        let label = if q.scope_only {
            "Smallest scope"
        } else {
            "Planner recommendation"
        };
        intro.push_str(&format!("\n\n{label}: {}", shown(recommended)));
    }
    intro.push_str(&format!(
        "\n\nWhy: {reason}\n\nOnly the answer and conditions you confirm here are recorded."
    ));
    let field = if q.options.is_empty() {
        format!(
            "Input({}, \"Your answer\", \"Type your answer\", true, {})",
            quote(FIELD_ANSWER),
            quote(earlier)
        )
    } else {
        let options: Vec<String> = q
            .options
            .iter()
            .enumerate()
            .map(|(i, option)| {
                let mut tags = Vec::new();
                if earlier_labels.contains(&option.as_str()) {
                    tags.push(REPORTED_EARLIER);
                }
                if q.recommended.as_deref() == Some(option.as_str()) {
                    tags.push(recommendation);
                }
                let effect = shown(q.effects.get(i).map_or("", String::as_str));
                let description = if tags.is_empty() {
                    effect
                } else {
                    format!("{}. {effect}", tags.join(" · "))
                };
                format!(
                    "{{label: {}, description: {}}}",
                    quote(option),
                    quote(description.trim())
                )
            })
            .collect();
        let value = if !earlier_is_option {
            String::new()
        } else if q.multiple {
            format!(
                ", [{}]",
                earlier_labels
                    .iter()
                    .map(|label| quote(label))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            format!(", {}", quote(earlier))
        };
        format!(
            "Choice({}, [{}], \"Your answer\", {}{value})\nother = Input({}, \"Other answer\", \"Type another answer instead\", true, {})",
            quote(FIELD_ANSWER),
            options.join(", "),
            q.multiple,
            quote(FIELD_OTHER),
            quote(if earlier_is_option { "" } else { earlier })
        )
    };
    let fields = if q.options.is_empty() {
        "answer, condition"
    } else {
        "answer, other, condition"
    };
    let ui = format!(
        "root = Stack([card, confirm, wait])\ncard = Card({}, [intro, {fields}])\nintro = Text({})\nanswer = {field}\ncondition = Input({}, \"Conditions or notes\", \"Optional\", true)\nconfirm = Button({}, \"primary\", \"confirm\")\nwait = Button({}, \"secondary\", \"wait\")",
        quote(&format!("{} · {}", shown(&q.id), shown(&q.text))),
        quote(&intro),
        quote(FIELD_CONDITION),
        quote(yes),
        quote(no),
    );
    json!({"action":"render.page","parameters":{"ui":ui,"title":"Owner confirmation","awaitAnswer":true}})
}

/// Whether `input` is a page of this module: the chat's controls, or the HTML of a page
/// issued before them.
pub(crate) fn is_page(input: &Value) -> bool {
    input["parameters"]["ui"]
        .as_str()
        .is_some_and(|ui| ui.contains(HEADING) && ui.contains("Confirmation C-"))
        || input["parameters"]["html"]
            .as_str()
            .is_some_and(|html| html.contains(MARKER))
}

/// Reads a page made of the chat's controls: `{button, value, values, notes, note}`.
fn ui_submission(
    data: &Value,
    envelope_note: Option<&Value>,
    q: &Question,
) -> Result<String, Refusal> {
    let fields = data.as_object().ok_or_else(invalid_answer)?;
    if fields
        .keys()
        .any(|key| !["button", "value", "values", "notes", "note"].contains(&key.as_str()))
    {
        return Err(invalid_answer());
    }
    let values = data["values"].as_object().ok_or_else(invalid_answer)?;
    if values
        .keys()
        .any(|key| ![FIELD_ANSWER, FIELD_OTHER, FIELD_CONDITION].contains(&key.as_str()))
    {
        return Err(invalid_answer());
    }
    let text = |key: &str| match values.get(key) {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(text)) => Ok(text.as_str()),
        _ => Err(invalid_answer()),
    };
    let other = text(FIELD_OTHER)?;
    let page = if q.options.is_empty() || !other.trim().is_empty() {
        let answer = if q.options.is_empty() {
            text(FIELD_ANSWER)?
        } else {
            other
        };
        json!({"choice":"text","answer":answer})
    } else {
        let picked: Vec<&str> = match values.get(FIELD_ANSWER) {
            Some(Value::String(label)) => vec![label.as_str()],
            Some(Value::Array(labels)) => labels
                .iter()
                .map(|label| label.as_str().ok_or_else(invalid_answer))
                .collect::<Result<_, _>>()?,
            _ => return Err(invalid_answer()),
        };
        if picked.len() > 1 && !q.multiple {
            return Err(invalid_answer());
        }
        let index = picked
            .iter()
            .map(|label| {
                q.options
                    .iter()
                    .position(|option| option == label)
                    .map(|i| i.to_string())
                    .ok_or_else(invalid_answer)
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(",");
        json!({"choice":"option","index":index})
    };
    // A note on the choice field is the owner's words too, so it goes with the conditions.
    let mut condition = text(FIELD_CONDITION)?.trim().to_string();
    if let Some(notes) = data.get("notes").filter(|notes| !notes.is_null()) {
        for note in notes.as_object().ok_or_else(invalid_answer)?.values() {
            let note = note.as_str().ok_or_else(invalid_answer)?.trim();
            if !note.is_empty() {
                if !condition.is_empty() {
                    condition.push_str("\n\n");
                }
                condition.push_str(note);
            }
        }
    }
    let mut page = page;
    page["condition"] = json!(condition);
    if let Some(note) = data.get("note") {
        page["note"] = note.clone();
    }
    submission(&page, envelope_note, q)
}

fn invalid_answer() -> Refusal {
    Refusal::new(
        "confirmation-invalid",
        "The confirmation page has no valid answer.",
        "Request the page again, choose an answer and confirm it.",
    )
}

fn read_note(value: Option<&Value>) -> Result<Option<&str>, Refusal> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.is_empty() => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        _ => Err(invalid_answer()),
    }
}

/// Read only fields sent by the page. Option numbers are control ids, never answer prose.
fn submission(
    data: &Value,
    envelope_note: Option<&Value>,
    q: &Question,
) -> Result<String, Refusal> {
    if data.get("values").is_some() {
        return ui_submission(data, envelope_note, q);
    }
    let fields = data.as_object().ok_or_else(invalid_answer)?;
    if fields.keys().any(|key| {
        !["button", "choice", "index", "answer", "condition", "note"].contains(&key.as_str())
    }) {
        return Err(invalid_answer());
    }
    let listed: String;
    let answer = match data.get("choice") {
        Some(Value::String(choice)) if choice == "option" && data.get("answer").is_none() => {
            let raw = data["index"].as_str().ok_or_else(invalid_answer)?;
            // A `multiple` question sends its picks as `0,2`; the answer lists them in
            // option order, one per line.
            let parts: Vec<&str> = if q.multiple {
                raw.split(',').collect()
            } else {
                vec![raw]
            };
            let mut picked = std::collections::BTreeSet::new();
            for part in parts {
                let index = part.parse::<usize>().map_err(|_| invalid_answer())?;
                if index.to_string() != part || index >= q.options.len() || !picked.insert(index) {
                    return Err(invalid_answer());
                }
            }
            listed = picked
                .iter()
                .map(|&i| q.options[i].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            listed.as_str()
        }
        Some(Value::String(choice)) if choice == "text" && data.get("index").is_none() => {
            data["answer"].as_str().ok_or_else(invalid_answer)?
        }
        // A page already open before the update sent an exact label, not an index.
        None if data.get("index").is_none() => {
            let text = data["answer"].as_str().ok_or_else(invalid_answer)?;
            if !q.options.is_empty() && !q.options.iter().any(|option| option == text) {
                return Err(invalid_answer());
            }
            text
        }
        _ => return Err(invalid_answer()),
    };
    if answer.trim().is_empty() {
        return Err(invalid_answer());
    }
    let condition = match data.get("condition") {
        None | Some(Value::Null) => "",
        Some(Value::String(text)) => text.as_str(),
        _ => return Err(invalid_answer()),
    };
    let data_note = read_note(data.get("note"))?;
    let envelope_note = read_note(envelope_note)?;
    if data_note.is_some() && envelope_note.is_some() && data_note != envelope_note {
        return Err(invalid_answer());
    }
    let mut result = answer.to_owned();
    for extra in [
        Some(condition).filter(|s| !s.is_empty()),
        data_note.or(envelope_note),
    ]
    .into_iter()
    .flatten()
    {
        result.push_str("\n\n");
        result.push_str(extra);
    }
    Ok(result)
}

/// The core's question form for a question that the agent asked. The form shows the earlier
/// answer first, then the other options, then [`NO`]. The owner can also type another
/// answer, which the harness adds to every form. `text` names the confirmation, so an old
/// form never matches a newer one.
pub(crate) fn form(ask: &Value) -> Value {
    let q = question_from_ask(ask);
    let text = ask["text"].as_str().expect("confirmation text");
    let wait = ask["options"]
        .as_array()
        .expect("agent question options")
        .iter()
        .find(|option| option["wait"] == true)
        .expect("wait option");
    let earlier = q
        .earlier_answer
        .as_deref()
        .or(q.recommended.as_deref())
        .unwrap_or_default();
    let earlier_labels: Vec<&str> = if q.multiple {
        earlier.lines().collect()
    } else {
        vec![earlier]
    };
    let option = |label: &str, effect: &str| {
        let description = if earlier_labels.contains(&label) {
            format!("{REPORTED_EARLIER}. {effect}")
        } else {
            effect.to_string()
        };
        json!({"label": label, "description": description.trim()})
    };
    let mut options: Vec<Value> = Vec::new();
    if q.options.is_empty() {
        // A free-text answer is an option only when it fits on one line.
        if !earlier.trim().is_empty() && !earlier.contains(['\n', '\r']) {
            options.push(option(earlier, ""));
        }
    } else {
        let mut ordered: Vec<usize> = (0..q.options.len()).collect();
        ordered.sort_by_key(|&i| !earlier_labels.contains(&q.options[i].as_str()));
        for i in ordered {
            options.push(option(
                &q.options[i],
                q.effects.get(i).map_or("", String::as_str),
            ));
        }
    }
    options.push(json!({"label": wait["label"], "description": wait["effect"]}));
    json!({"questions":[{"header":confirm::HEADER,"question":format!("{text}\n\nPick an answer, or type another one. Only the answer you give here is recorded."),"multiple":q.multiple,"options":options}]})
}

/// Reads the picks of the core's form against the bound question. All picks must be options,
/// or the one pick is the owner's typed answer.
fn form_answer(picks: &[&str], q: &Question) -> Result<String, Refusal> {
    let picks: Vec<&str> = picks
        .iter()
        .copied()
        .filter(|pick| !pick.trim().is_empty())
        .collect();
    let indexes: Option<Vec<usize>> = picks
        .iter()
        .map(|pick| q.options.iter().position(|option| option == pick))
        .collect();
    match (indexes, picks.as_slice()) {
        (_, []) => Err(invalid_answer()),
        (Some(indexes), [_, ..]) if !q.options.is_empty() => {
            if indexes.len() > 1 && !q.multiple {
                return Err(invalid_answer());
            }
            let index = indexes
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(",");
            submission(&json!({"choice":"option","index":index}), None, q)
        }
        (_, [typed]) => submission(&json!({"choice":"text","answer":typed}), None, q),
        _ => Err(invalid_answer()),
    }
}

/// Records the owner's answer from the core's question form. The adapter forwarded the
/// completed form with the confirmation's nonce, so the agent did not write it.
pub(crate) fn confirmed_form(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    picks: &[&str],
) -> Result<Value, Refusal> {
    record(repo, pending, answerer, "confirmation-prompt", &|q| {
        form_answer(picks, q)
    })
}

pub(crate) fn confirmed(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    data: &Value,
    note: Option<&Value>,
) -> Result<Value, Refusal> {
    record(repo, pending, answerer, "confirmation-page", &|q| {
        submission(data, note, q)
    })
}

fn record(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    source: &str,
    read: &dyn Fn(&Question) -> Result<String, Refusal>,
) -> Result<Value, Refusal> {
    let run = pending["run"].as_str().ok_or_else(stale)?;
    let id = pending["params"]["question"].as_str().ok_or_else(stale)?;
    let initial = state::load(&repo.common_dir, run)?;
    let answer = read(question(repo, &initial, id)?)?;
    let engine = crate::cli_support::engine_for(repo.top.clone())?;
    let mut check = |st: &RunState| {
        if !confirm::allowed_session(repo, pending, answerer)
            || pending["snapshot"].as_str() != Some(confirm::state_digest(st).as_str())
            || pending["binding"].as_str() != Some(questions_digest(repo, run)?.as_str())
            || read(question(repo, st, id)?)? != answer
        {
            return Err(stale());
        }
        confirm::check_generation(repo, pending)
    };
    let request = json!({"op":"answer","session":answerer,"run":run,"question":id,"source":source});
    let mut result = engine.agent_page_answer(repo, run, id, &answer, &mut check, &request)?;
    let holder = result["holder"]["session"].as_str().unwrap_or(answerer);
    result["text"] = json!(if holder == answerer {
        "The owner's answer was recorded from the confirmation. Call next.".to_string()
    } else {
        format!(
            "The owner's answer was recorded. Send any message to the holder chat {holder} to continue. Do not call next here: it would move the run to this chat."
        )
    });
    Ok(result)
}
