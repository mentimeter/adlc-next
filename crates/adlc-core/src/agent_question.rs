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
const RECOMMENDED: &str = "Recommended";
const SMALLEST_SCOPE: &str = "Smallest scope";
pub(crate) const NATIVE_UNAVAILABLE: &str = "This run uses a native-question harness that cannot forward proof of a confirmation page. Do not relay an answer or use a question form. Wait, or ask the owner to stop this run and start a new one in OpenCode with OpenChamber; a different chat cannot confirm this run.";

/// How the owner can confirm a marked question in the chat that holds the run (contract §7.2,
/// "Packet field: `nextStep`").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// The harness has a question tool, so the form of `confirmPrompt` is available.
    QuestionTool,
    /// Only the page of `confirmPage` is available.
    Page,
    /// Neither is available, so the run waits.
    Neither,
}

/// The route that confirms a marked question of this run. The question tool comes first, as in
/// the instruction of the `confirm` reply. A run in eval mode, and a run on a native-question
/// harness, have no route.
pub(crate) fn route(st: &RunState) -> Route {
    if st.eval || crate::engine::no_approve_action(st) {
        return Route::Neither;
    }
    let has = |capability: &str| st.capabilities.get(capability) == Some(&true);
    if has("questions") {
        Route::QuestionTool
    } else if has("approvalPage") {
        Route::Page
    } else {
        Route::Neither
    }
}

/// What the form and the page put first and select, with its tag: the earlier answer that the
/// agent reported, else the planner's recommendation (`Smallest scope` with `scopeOnly`), else
/// nothing. Only a reported earlier answer gets the earlier-answer tag, so the owner never reads
/// a recommendation as something that the agent reported.
pub(crate) fn lead(q: &Question) -> Option<(&'static str, &str)> {
    if let Some(earlier) = q.earlier_answer.as_deref() {
        return Some((REPORTED_EARLIER, earlier));
    }
    q.recommended.as_deref().map(|recommended| {
        (
            if q.scope_only {
                SMALLEST_SCOPE
            } else {
                RECOMMENDED
            },
            recommended,
        )
    })
}

/// The labels of [`lead`]: one per line on a `multiple` question.
pub(crate) fn lead_labels(q: &Question) -> Vec<&str> {
    let text = lead(q).map_or("", |(_, text)| text);
    if q.multiple {
        text.lines().collect()
    } else {
        vec![text]
    }
}

/// The `done` refusal's next action for the main agent while the first open question is marked,
/// or `None` when the question is not marked or no route confirms it (contract §7.2, "Refusals").
pub(crate) fn done_next(st: &RunState) -> Option<String> {
    let first = st.questions.first()?;
    if !marked(st, first) || route(st) == Route::Neither {
        return None;
    }
    Some(format!(
        "Call next to see the open question, then call confirm with kind {KIND} and params.question {}. Do not submit it with answer: ADLC refuses that answer.",
        first.id
    ))
}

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
    let start = lead(&q).map_or("", |(_, text)| text);
    // On a `multiple` question the answer can be a list: one label per line.
    let start_labels = lead_labels(&q);
    let earlier_is_option = !q.options.is_empty()
        && !start_labels.is_empty()
        && start_labels
            .iter()
            .all(|label| q.options.iter().any(|option| option == label));
    let recommendation = if q.scope_only {
        SMALLEST_SCOPE
    } else {
        RECOMMENDED
    };
    let reason = shown(q.reason.as_deref().unwrap_or_default());
    let mut intro = format!("Confirmation C-{nonce} · {HEADING} · Run {}", shown(run));
    if let Some((tag, _)) = lead(&q) {
        intro.push_str(&format!(
            "\n\n{tag}: **{}**",
            shown(&start_labels.join(", "))
        ));
    }
    if let Some(worktree) = worktree {
        intro.push_str(&format!(
            "\n\nWorktree: {}",
            shown(&worktree.display().to_string())
        ));
    }
    if let Some(recommended) = q
        .recommended
        .as_deref()
        .filter(|r| q.earlier_answer.is_some() && *r != start)
    {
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
            quote(start)
        )
    } else {
        let options: Vec<String> = q
            .options
            .iter()
            .enumerate()
            .map(|(i, option)| {
                let mut tags = Vec::new();
                if q.earlier_answer.is_some() && start_labels.contains(&option.as_str()) {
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
                start_labels
                    .iter()
                    .map(|label| quote(label))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            format!(", {}", quote(start))
        };
        format!(
            "Choice({}, [{}], \"Your answer\", {}{value})\nother = Input({}, \"Other answer\", \"Type another answer instead\", true, {})",
            quote(FIELD_ANSWER),
            options.join(", "),
            q.multiple,
            quote(FIELD_OTHER),
            quote(if earlier_is_option { "" } else { start })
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

/// ADLC's question form for a question that the agent asked. The form shows [`lead`] first (the
/// earlier answer, else the recommendation), then the other options, then [`NO`]. The owner can also type another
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
    let start = lead(&q).map_or("", |(_, text)| text);
    let start_labels = lead_labels(&q);
    let option = |label: &str, effect: &str| {
        let description = match lead(&q) {
            Some((tag, _)) if start_labels.contains(&label) => format!("{tag}. {effect}"),
            _ => effect.to_string(),
        };
        json!({"label": label, "description": description.trim()})
    };
    let mut options: Vec<Value> = Vec::new();
    if q.options.is_empty() {
        // A free-text answer is an option only when it fits on one line.
        if !start.trim().is_empty() && !start.contains(['\n', '\r']) {
            options.push(option(start, ""));
        }
    } else {
        let mut ordered: Vec<usize> = (0..q.options.len()).collect();
        ordered.sort_by_key(|&i| !start_labels.contains(&q.options[i].as_str()));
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

/// Reads the picks of ADLC's form against the bound question. All picks must be options,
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

/// Records the owner's answer from ADLC's question form. The adapter forwarded the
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Engine, state};
    use serde_json::{Value, json};
    use std::path::Path;

    const TICKET: &str = include_str!("../../adlc-ticket/tests/fixtures/tickets/good/basic.json");
    const SPEC: &str = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md");

    fn form_for(ask: &Value) -> Value {
        form(ask)
    }

    type SubmissionRow = (
        &'static str,
        Question,
        Value,
        Option<Value>,
        Result<&'static str, &'static str>,
    );
    type FormRow = (
        &'static str,
        Question,
        Vec<&'static str>,
        Result<&'static str, &'static str>,
    );

    fn question(
        id: &str,
        text: &str,
        options: &[(&str, &str)],
        recommended: Option<&str>,
        earlier: Option<&str>,
    ) -> Question {
        Question {
            id: id.into(),
            text: text.into(),
            options: options.iter().map(|(label, _)| (*label).into()).collect(),
            effects: options.iter().map(|(_, effect)| (*effect).into()).collect(),
            recommended: recommended.map(str::to_owned),
            earlier_answer: earlier.map(str::to_owned),
            reason: Some("Keeps rows portable.".into()),
            ..Default::default()
        }
    }

    fn ask_for(q: &Question) -> Value {
        let text = format!("Confirmation C-test\n\n{HEADING}");
        let run = "T-0000000000000000000000000A";
        let mut ask = crate::engine::owner_ask::confirmation(
            KIND,
            &json!({"run":run,"question":q.id}),
            Some(run),
            &text,
            YES,
            NO,
            "Confirm the owner's decision.",
        );
        crate::engine::owner_ask::agent_confirmation(&mut ask, q, run, None);
        ask
    }

    #[test]
    fn page_and_form_render_each_question_shape() {
        let formats = question(
            "D1",
            "Which format?",
            &[
                ("CSV", "Rows open in any spreadsheet."),
                ("TSV", "Rows keep commas inside cells."),
            ],
            Some("CSV"),
            Some("TSV"),
        );
        let ask = ask_for(&formats);
        let ui = page(&ask)["parameters"]["ui"].as_str().unwrap().to_owned();
        assert!(
            ui.contains("Earlier answer, as the agent reports it: **TSV**"),
            "{ui}"
        );
        assert!(ui.contains("Planner recommendation: CSV"), "{ui}");
        assert!(ui.contains("Why: Keeps rows portable."), "{ui}");
        assert!(
            ui.contains("Only the answer and conditions you confirm here are recorded."),
            "{ui}"
        );
        assert!(
            ui.contains(
                r#"{label: "CSV", description: "Recommended. Rows open in any spreadsheet."}"#
            ),
            "{ui}"
        );
        assert!(
            ui.contains(
                r#"{label: "TSV", description: "Earlier answer, as the agent reports it. Rows keep commas inside cells."}"#
            ),
            "{ui}"
        );
        assert!(ui.contains(r#""Your answer", false, "TSV")"#), "{ui}");
        let form = form_for(&ask);
        assert_eq!(
            form["questions"][0]["question"],
            format!(
                "{}\n\nPick an answer, or type another one. Only the answer you give here is recorded.",
                ask["text"].as_str().unwrap()
            )
        );
        let options = form["questions"][0]["options"].as_array().unwrap();
        assert_eq!(options[0]["label"], "TSV", "{form}");
        assert!(
            options[0]["description"]
                .as_str()
                .unwrap()
                .starts_with(REPORTED_EARLIER),
            "{form}"
        );
        assert_eq!(options[1]["label"], "CSV", "{form}");
        assert_eq!(options[2]["label"], NO, "{form}");

        let mut scoped = formats.clone();
        scoped.scope_only = true;
        let ask = ask_for(&scoped);
        let ui = page(&ask)["parameters"]["ui"].as_str().unwrap().to_owned();
        assert!(ui.contains("Smallest scope: CSV"), "{ui}");
        assert!(!ui.contains("Planner recommendation:"), "{ui}");
        assert!(
            ui.contains(
                r#"{label: "CSV", description: "Smallest scope. Rows open in any spreadsheet."}"#
            ),
            "{ui}"
        );

        let explicit = question(
            "D1",
            "Which format?",
            &[
                ("CSV", "Rows open in any spreadsheet."),
                ("TSV", "Rows keep commas inside cells."),
            ],
            Some("TSV"),
            Some("CSV"),
        );
        let ask = ask_for(&explicit);
        let ui = page(&ask)["parameters"]["ui"].as_str().unwrap().to_owned();
        assert!(
            ui.contains("Earlier answer, as the agent reports it: **CSV**"),
            "{ui}"
        );
        assert!(ui.contains("Planner recommendation: TSV"), "{ui}");
        assert!(ui.contains(r#""Your answer", false, "CSV")"#), "{ui}");
        assert!(
            ui.contains(
                r#"{label: "CSV", description: "Earlier answer, as the agent reports it. Rows open in any spreadsheet."}"#
            ),
            "{ui}"
        );
        assert!(
            ui.contains(
                r#"{label: "TSV", description: "Recommended. Rows keep commas inside cells."}"#
            ),
            "{ui}"
        );

        let number = question(
            "D1",
            "Which format?",
            &[
                ("#2 ", "Uses the first format."),
                ("Second", "Uses the second format."),
            ],
            Some("#2 "),
            None,
        );
        let ask = ask_for(&number);
        assert!(
            page(&ask)["parameters"]["ui"]
                .as_str()
                .unwrap()
                .contains(r##""Your answer", false, "#2 ")"##)
        );
        let form = form_for(&ask);
        assert_eq!(form["questions"][0]["options"][0]["label"], "#2 ");
        // The planner's recommendation leads, and it is never called the agent's earlier answer.
        assert_eq!(
            form["questions"][0]["options"][0]["description"],
            "Recommended. Uses the first format.",
            "{form}"
        );

        let free = question(
            "D1",
            "Which file name? \u{202e}<b>text</b>",
            &[],
            Some("rows.csv"),
            None,
        );
        let ask = ask_for(&free);
        let ui = page(&ask)["parameters"]["ui"].as_str().unwrap().to_owned();
        assert!(
            ui.contains(r#"Input("answer", "Your answer", "Type your answer", true, "rows.csv")"#),
            "{ui}"
        );
        assert!(!ui.contains("Other answer"), "{ui}");
        assert!(ui.contains("\\\\u{202E}<b>text</b>"), "{ui}");
        assert!(!ui.contains('\u{202e}'), "{ui}");
        let form = form_for(&ask);
        assert_eq!(
            form["questions"][0]["options"][0]["label"], "rows.csv",
            "{form}"
        );
        assert_eq!(
            form["questions"][0]["options"][0]["description"], "Recommended.",
            "{form}"
        );

        let multiline = question(
            "D1",
            "Which file name?",
            &[],
            None,
            Some("rows\r\nlast.csv"),
        );
        let ask = ask_for(&multiline);
        assert!(
            page(&ask)["parameters"]["ui"]
                .as_str()
                .unwrap()
                .contains(r#"true, "rows\r\nlast.csv")"#)
        );
        let form = form_for(&ask);
        assert_eq!(
            form["questions"][0]["options"].as_array().unwrap().len(),
            1,
            "{form}"
        );
        assert_eq!(form["questions"][0]["options"][0]["label"], NO);

        let script = question(
            "D1",
            "Which file name?",
            &[],
            None,
            Some("first</script><b>last</b>"),
        );
        let ask = ask_for(&script);
        assert!(
            page(&ask)["parameters"]["ui"]
                .as_str()
                .unwrap()
                .contains(r#"true, "first</script><b>last</b>")"#)
        );

        let mut multiple = question(
            "D1",
            "Which formats?",
            &[
                ("CSV", "Rows open in any spreadsheet."),
                ("TSV", "Rows keep commas inside cells."),
            ],
            Some("TSV"),
            Some("CSV\nTSV"),
        );
        multiple.multiple = true;
        let ask = ask_for(&multiple);
        let ui = page(&ask)["parameters"]["ui"].as_str().unwrap().to_owned();
        assert!(
            ui.contains("Earlier answer, as the agent reports it: **CSV, TSV**"),
            "{ui}"
        );
        assert!(
            ui.contains(r#""Your answer", true, ["CSV", "TSV"])"#),
            "{ui}"
        );
        assert!(
            ui.contains(
                r#"{label: "TSV", description: "Earlier answer, as the agent reports it · Recommended. Rows keep commas inside cells."}"#
            ),
            "{ui}"
        );
        let form = form_for(&ask);
        assert_eq!(form["questions"][0]["multiple"], true);
        let options = form["questions"][0]["options"].as_array().unwrap();
        assert_eq!(options[0]["label"], "CSV", "{form}");
        assert_eq!(options[1]["label"], "TSV", "{form}");
        assert_eq!(options[2]["label"], NO, "{form}");

        // The first option of the form and the preselected value of the page, by what the
        // question carries: a reported earlier answer, a recommendation, or neither.
        let formats = [
            ("CSV", "Rows open in any spreadsheet."),
            ("TSV", "Rows keep commas inside cells."),
        ];
        let scoped = Question {
            scope_only: true,
            ..question("D1", "Which format?", &formats, Some("TSV"), None)
        };
        type LeadRow<'a> = (
            &'a str,
            Question,
            Vec<&'a str>,
            Vec<&'a str>,
            Vec<(&'a str, &'a str)>,
        );
        let rows: Vec<LeadRow> = vec![
            (
                "earlier answer",
                question("D1", "Which format?", &formats, Some("CSV"), Some("TSV")),
                vec![
                    "Earlier answer, as the agent reports it: **TSV**",
                    r#""Your answer", false, "TSV")"#,
                ],
                vec![],
                vec![
                    (
                        "TSV",
                        "Earlier answer, as the agent reports it. Rows keep commas inside cells.",
                    ),
                    ("CSV", "Rows open in any spreadsheet."),
                ],
            ),
            (
                "recommendation only",
                question("D1", "Which format?", &formats, Some("TSV"), None),
                vec![
                    "Recommended: **TSV**",
                    r#""Your answer", false, "TSV")"#,
                    r#"{label: "TSV", description: "Recommended. Rows keep commas inside cells."}"#,
                    r#"{label: "CSV", description: "Rows open in any spreadsheet."}"#,
                ],
                vec!["Earlier answer", "Planner recommendation"],
                vec![
                    ("TSV", "Recommended. Rows keep commas inside cells."),
                    ("CSV", "Rows open in any spreadsheet."),
                ],
            ),
            (
                "scope-only recommendation",
                scoped,
                vec![
                    "Smallest scope: **TSV**",
                    r#"{label: "TSV", description: "Smallest scope. Rows keep commas inside cells."}"#,
                ],
                vec!["Earlier answer", "Recommended"],
                vec![
                    ("TSV", "Smallest scope. Rows keep commas inside cells."),
                    ("CSV", "Rows open in any spreadsheet."),
                ],
            ),
            (
                "no advice",
                question("D1", "Which format?", &formats, None, None),
                vec![
                    r#""Your answer", false)"#,
                    r#"{label: "CSV", description: "Rows open in any spreadsheet."}"#,
                ],
                vec!["Earlier answer", "Recommended", "Smallest scope"],
                vec![
                    ("CSV", "Rows open in any spreadsheet."),
                    ("TSV", "Rows keep commas inside cells."),
                ],
            ),
            (
                "free text with a recommendation",
                question("D1", "Which file name?", &[], Some("rows.csv"), None),
                vec![
                    "Recommended: **rows.csv**",
                    r#"Input("answer", "Your answer", "Type your answer", true, "rows.csv")"#,
                ],
                vec!["Earlier answer"],
                vec![("rows.csv", "Recommended.")],
            ),
            (
                "free text with no advice",
                question("D1", "Which file name?", &[], None, None),
                vec![r#"Input("answer", "Your answer", "Type your answer", true, "")"#],
                vec!["Earlier answer", "Recommended", "**"],
                vec![],
            ),
        ];
        for (name, q, has, lacks, options) in rows {
            let ask = ask_for(&q);
            let ui = page(&ask)["parameters"]["ui"].as_str().unwrap().to_owned();
            for part in has {
                assert!(ui.contains(part), "{name}: {part}: {ui}");
            }
            for part in lacks {
                assert!(!ui.contains(part), "{name}: {part}: {ui}");
            }
            let form = form_for(&ask);
            let shown: Vec<(&str, &str)> = form["questions"][0]["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    (
                        o["label"].as_str().unwrap(),
                        o["description"].as_str().unwrap(),
                    )
                })
                .collect();
            let (last, listed) = shown.split_last().unwrap();
            assert_eq!(last.0, NO, "{name}: {form}");
            assert_eq!(listed, options.as_slice(), "{name}: {form}");
            // The decision lists the same first option, and calls an option `reported` only for
            // an earlier answer that the agent reported.
            let decision = ask["options"].as_array().unwrap();
            assert_eq!(decision[0]["label"], shown[0].0, "{name}: {ask}");
            assert_eq!(
                decision.iter().any(|o| o["reported"] == true),
                q.earlier_answer.is_some(),
                "{name}: {ask}"
            );
        }
    }

    #[test]
    fn submissions_accept_and_refuse_each_answer_shape() {
        let single = question(
            "D1",
            "Which format?",
            &[("CSV", "Rows open."), ("TSV", "Rows keep commas.")],
            Some("CSV"),
            None,
        );
        let number = question(
            "D1",
            "Which format?",
            &[("#2 ", "First."), ("Second", "Second.")],
            Some("#2 "),
            None,
        );
        let free = question("D1", "Which file name?", &[], None, None);
        let mut multiple = single.clone();
        multiple.multiple = true;
        let pick = |answer: Value, other: &str, condition: &str| {
            json!({"button":"Confirm answer","value":"confirm",
                "values":{"answer":answer,"other":other,"condition":condition}})
        };
        let external_note = {
            let mut data = pick(json!("TSV"), "", "");
            data["note"] = json!("Keep the header.");
            data
        };
        let same_note = {
            let mut data = pick(json!("TSV"), "", "");
            data["note"] = json!("Keep the header.");
            data
        };
        let conflicting_note = {
            let mut data = pick(json!("TSV"), "", "");
            data["note"] = json!("Different note");
            data
        };
        let keep = json!("Keep the header.");
        // (name, question, request, envelope note, result)
        let rows: Vec<SubmissionRow> = vec![
            (
                "option",
                single.clone(),
                pick(json!("TSV"), "", ""),
                None,
                Ok("TSV"),
            ),
            (
                "number-like label",
                number.clone(),
                pick(json!("#2 "), "", ""),
                None,
                Ok("#2 "),
            ),
            (
                "invalid option",
                number.clone(),
                pick(json!("Not an option"), "", ""),
                None,
                Err("confirmation-invalid"),
            ),
            (
                "legacy number label",
                number.clone(),
                json!({"button":"Confirm answer","answer":"#2 "}),
                None,
                Ok("#2 "),
            ),
            (
                "legacy option",
                single.clone(),
                json!({"button":"Confirm answer","answer":"TSV"}),
                None,
                Ok("TSV"),
            ),
            (
                "legacy not an option",
                single.clone(),
                json!({"button":"Confirm answer","answer":"XML"}),
                None,
                Err("confirmation-invalid"),
            ),
            (
                "free text",
                free.clone(),
                pick(json!("archive.csv"), "", ""),
                None,
                Ok("archive.csv"),
            ),
            (
                "multiline",
                free.clone(),
                pick(json!("rows\r\nlast.csv"), "", ""),
                None,
                Ok("rows\r\nlast.csv"),
            ),
            (
                "script value",
                free.clone(),
                pick(json!("first</script><b>last</b>"), "", ""),
                None,
                Ok("first</script><b>last</b>"),
            ),
            (
                "other and condition",
                single.clone(),
                pick(json!("TSV"), "Use a different format", "Only on Tuesdays."),
                None,
                Ok("Use a different format\n\nOnly on Tuesdays."),
            ),
            (
                "condition",
                single.clone(),
                pick(json!("TSV"), "", "Only when it is safe."),
                None,
                Ok("TSV\n\nOnly when it is safe."),
            ),
            (
                "external note",
                single.clone(),
                external_note,
                None,
                Ok("TSV\n\nKeep the header."),
            ),
            (
                "envelope note",
                single.clone(),
                pick(json!("TSV"), "", ""),
                Some(keep.clone()),
                Ok("TSV\n\nKeep the header."),
            ),
            (
                "same note twice",
                single.clone(),
                same_note,
                Some(keep.clone()),
                Ok("TSV\n\nKeep the header."),
            ),
            (
                "conflicting notes",
                single.clone(),
                conflicting_note,
                Some(keep),
                Err("confirmation-invalid"),
            ),
            (
                "multiple picks",
                multiple.clone(),
                pick(json!(["CSV", "TSV"]), "", ""),
                None,
                Ok("CSV\nTSV"),
            ),
            (
                "multiple picks in reverse",
                multiple.clone(),
                pick(json!(["TSV", "CSV"]), "", ""),
                None,
                Ok("CSV\nTSV"),
            ),
            (
                "two picks on a single question",
                single.clone(),
                pick(json!(["CSV", "TSV"]), "", ""),
                None,
                Err("confirmation-invalid"),
            ),
        ];
        for (name, q, data, note, expected) in rows {
            let got = submission(&data, note.as_ref(), &q);
            match (got, expected) {
                (Ok(text), Ok(expected)) => assert_eq!(text, expected, "{name}"),
                (Err(error), Err(code)) => assert_eq!(error.code, code, "{name}"),
                (got, expected) => panic!("{name}: got {got:?}, expected {expected:?}"),
            }
        }
        let forms: Vec<FormRow> = vec![
            ("form option", single.clone(), vec!["TSV"], Ok("TSV")),
            (
                "form typed answer",
                single.clone(),
                vec!["Use JSON"],
                Ok("Use JSON"),
            ),
            (
                "form free text",
                free.clone(),
                vec!["archive.csv"],
                Ok("archive.csv"),
            ),
            (
                "form multiple",
                multiple.clone(),
                vec!["CSV", "TSV"],
                Ok("CSV\nTSV"),
            ),
            (
                "form two picks on one",
                single.clone(),
                vec!["CSV", "TSV"],
                Err("confirmation-invalid"),
            ),
            (
                "form empty",
                single.clone(),
                vec![],
                Err("confirmation-invalid"),
            ),
            (
                "form extra pick",
                single.clone(),
                vec!["TSV", "Other"],
                Err("confirmation-invalid"),
            ),
        ];
        for (name, q, picks, expected) in forms {
            let got = form_answer(&picks, &q);
            match (got, expected) {
                (Ok(text), Ok(expected)) => assert_eq!(text, expected, "{name}"),
                (Err(error), Err(code)) => assert_eq!(error.code, code, "{name}"),
                (got, expected) => panic!("{name}: got {got:?}, expected {expected:?}"),
            }
        }
    }

    struct FlowFixture {
        _scratch: crate::testutil::Scratch,
        repo: Repo,
        engine: Engine,
        run: String,
        settings_path: std::path::PathBuf,
        _settings: crate::settings::TestSettingsGuard,
    }

    fn plan_done(engine: &Engine, top: &Path, run: &str) -> Value {
        let done = json!({"op":"done","session":"s-1"});
        let reply = engine.handle(&done);
        if reply["refusal"]["code"] != "uncommitted-changes" {
            return reply;
        }
        let folder = format!(".adlc/changes/{}", state::folder_at(top, run));
        crate::testutil::git(top, &["add", "--", &folder]).unwrap();
        crate::testutil::git(
            top,
            &[
                "commit",
                "-q",
                "-m",
                "chore(plan): update plan files",
                "--",
                &folder,
            ],
        )
        .unwrap();
        engine.handle(&done)
    }

    fn flow_fixture(
        label: &str,
        questions: Value,
        capabilities: Value,
        personal: Value,
    ) -> FlowFixture {
        let top = crate::testutil::temp_repo(label);
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}})
                .to_string(),
        )
        .unwrap();
        crate::testutil::git(&top, &["add", "--", ".adlc/config.json"]).unwrap();
        crate::testutil::git(&top, &["commit", "-q", "--no-gpg-sign", "-m", "Base"]).unwrap();
        let settings_path = top.join(".git/personal/settings.json");
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        let mut personal = personal;
        if !personal["questions"].is_object() {
            personal["questions"] = json!({});
        }
        personal["questions"]["level"] = json!("close-calls");
        if personal["questions"]["agentAnswers"].is_null() {
            personal["questions"]["agentAnswers"] = json!(false);
        }
        std::fs::write(&settings_path, personal.to_string()).unwrap();
        let settings = crate::settings::test_settings(&settings_path);
        let engine = Engine::new(top.to_path_buf(), crate::steps::planning());
        let started = engine.handle(&json!({
            "op":"start","session":"s-1","request":"Export rows","capabilities":capabilities
        }));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap().to_owned();
        let folder = top.join(format!(".adlc/changes/{}", state::folder_at(&top, &run)));
        std::fs::create_dir_all(&folder).unwrap();
        let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
        ticket["id"] = json!(run);
        ticket["decisions"] = json!([]);
        std::fs::write(folder.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(folder.join("spec.md"), SPEC).unwrap();
        std::fs::write(folder.join("questions.json"), questions.to_string()).unwrap();
        let reply = plan_done(&engine, &top, &run);
        assert_eq!(reply["step"], "questions", "{reply}");
        let repo = crate::git::discover(&top).unwrap();
        FlowFixture {
            _scratch: top,
            repo,
            engine,
            run,
            settings_path,
            _settings: settings,
        }
    }

    fn marked_formats() -> Value {
        json!([
            {"id":"D1","text":"Which format?","options":[
                {"label":"CSV","effect":"Rows open in any spreadsheet."},
                {"label":"TSV","effect":"Rows keep commas inside cells."}
            ],"recommended":"CSV","earlierAnswer":"TSV","askedByAgent":true,"reason":"Keeps rows portable."},
            {"id":"D2","text":"Add a header row?","options":[
                {"label":"Add a header row","effect":"Each column gets a name."},
                {"label":"No header row","effect":"Rows start with data."}
            ],"recommended":"Add a header row","reason":"Names each column."}
        ])
    }

    #[test]
    fn away_answers_skip_a_question_marked_as_asked_by_the_agent() {
        let fixture = flow_fixture(
            "agent-question-away",
            marked_formats(),
            json!({"questions":true,"approvalPage":true}),
            json!({"owner":{"away":"5m"}}),
        );
        let mut st = state::load(&fixture.repo.common_dir, &fixture.run).unwrap();
        st.asked.insert("D1".into(), 1);
        st.asked.insert("D2".into(), 1);
        state::save_atomic(&state::run_dir(&fixture.repo.common_dir, &fixture.run), &st).unwrap();
        let eligible: Vec<String> = fixture
            .engine
            .eligible_away_questions(&st, &fixture.repo, &[])
            .into_iter()
            .map(|q| q.id)
            .collect();
        assert_eq!(eligible, ["D2"], "away must skip marked D1");
        let taken = fixture
            .engine
            .take_away_answers(&mut st, &fixture.repo, &[])
            .unwrap_or_else(|error| panic!("{}", error.refusal.message));
        assert_eq!(taken.len(), 1, "{taken:?}");
        assert_eq!(taken[0].question, "D2");
        assert_eq!(taken[0].text, "Add a header row");
        assert_eq!(taken[0].by, state::AnswerBy::Away);
        assert!(
            st.questions.iter().any(|q| q.id == "D1"),
            "{:?}",
            st.questions
        );
        assert!(
            !st.answers.iter().any(|a| a.question == "D1"),
            "{:?}",
            st.answers
        );
    }

    #[test]
    fn a_marked_question_waits_without_a_page_or_native_harness() {
        // No page capability: the ordinary answer path still refuses, and the run waits.
        let no_page = flow_fixture(
            "agent-question-no-page",
            marked_formats(),
            json!({"questions":true,"approvalPage":false}),
            json!({}),
        );
        let packet = no_page.engine.handle(&json!({"op":"next","session":"s-1"}));
        assert_eq!(packet["questions"][0]["askedByAgent"], true, "{packet}");
        assert!(
            packet["instruction"]
                .as_str()
                .unwrap()
                .contains("If confirmPage or the page tool is unavailable"),
            "{packet}"
        );
        let relay = no_page.engine.handle(&json!({
            "op":"answer","session":"s-1","question":"D1","text":"TSV"
        }));
        assert_eq!(relay["refusal"]["code"], "confirmation-required", "{relay}");
        let forged = no_page.engine.handle(&json!({
            "op":"confirm","session":"s-1","kind":"agent-question",
            "params":{"run":no_page.run,"question":"D1"},"reply":"yes"
        }));
        assert_eq!(forged["refusal"]["code"], "confirmation-kind", "{forged}");
        let ordinary = no_page.engine.handle(&json!({
            "op":"answer","session":"s-1","question":"D2","text":"Add a header row"
        }));
        assert_eq!(ordinary["ok"], true, "{ordinary}");
        let _ = no_page.engine.handle(&json!({"op":"next","session":"s-1"}));
        let st = state::load(&no_page.repo.common_dir, &no_page.run).unwrap();
        assert!(
            st.questions.iter().any(|q| q.id == "D1"),
            "{:?}",
            st.questions
        );
        assert!(
            !st.answers.iter().any(|a| a.question == "D1"),
            "{:?}",
            st.answers
        );

        // Native-question harness: the prompt cannot forward page proof, so confirm is unavailable.
        let native = flow_fixture(
            "agent-question-native",
            marked_formats(),
            json!({"questions":true,"approvalPage":false,"nativeQuestion":true}),
            json!({}),
        );
        let packet = native.engine.handle(&json!({"op":"next","session":"s-1"}));
        assert!(
            packet["instruction"]
                .as_str()
                .unwrap()
                .contains("native-question harness"),
            "{packet}"
        );
        let relay = native.engine.handle(&json!({
            "op":"answer","session":"s-1","question":"D1","text":"TSV"
        }));
        assert_eq!(relay["refusal"]["code"], "confirmation-required", "{relay}");
        assert!(
            relay["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("OpenCode with OpenChamber"),
            "{relay}"
        );
        let unavailable = native.engine.handle(&json!({
            "op":"confirm","session":"s-1","kind":"agent-question",
            "params":{"run":native.run,"question":"D1"},"reason":"Confirm the answer"
        }));
        assert_eq!(
            unavailable["refusal"]["code"], "confirmation-unavailable",
            "{unavailable}"
        );
        assert!(unavailable.get("forward").is_none(), "{unavailable}");
        let st = state::load(&native.repo.common_dir, &native.run).unwrap();
        assert!(
            !st.answers.iter().any(|a| a.question == "D1"),
            "{:?}",
            st.answers
        );
    }

    #[test]
    fn agent_answers_record_the_earlier_answer_only_when_the_owner_opted_in() {
        let fixture = flow_fixture(
            "agent-question-agent-answer",
            json!([
                {"id":"D1","text":"Which format?","options":[
                    {"label":"CSV","effect":"Rows open in any spreadsheet."},
                    {"label":"TSV","effect":"Rows keep commas inside cells."}
                ],"recommended":"TSV","earlierAnswer":"TSV","askedByAgent":true,"reason":"Keeps the earlier choice."},
                {"id":"D2","text":"Add a header row?","options":[
                    {"label":"Add a header row","effect":"Each column gets a name."},
                    {"label":"No header row","effect":"Rows start with data."}
                ],"recommended":"Add a header row","reason":"Names each column."}
            ]),
            json!({"questions":true,"approvalPage":true}),
            json!({}),
        );
        // With agent answers off, the earlier answer stays reported and D1 stays open.
        let _ = fixture.engine.handle(&json!({"op":"next","session":"s-1"}));
        let st = state::load(&fixture.repo.common_dir, &fixture.run).unwrap();
        assert!(
            st.questions.iter().any(|q| q.id == "D1"),
            "{:?}",
            st.questions
        );
        assert!(
            !st.answers.iter().any(|a| a.question == "D1"),
            "{:?}",
            st.answers
        );

        // With agent answers on, the earlier answer counts as the agent's, without a page.
        std::fs::write(
            &fixture.settings_path,
            json!({"questions":{"level":"close-calls","agentAnswers":true}}).to_string(),
        )
        .unwrap();
        let packet = fixture.engine.handle(&json!({"op":"next","session":"s-1"}));
        let st = state::load(&fixture.repo.common_dir, &fixture.run).unwrap();
        let recorded = st
            .answers
            .iter()
            .find(|a| a.question == "D1")
            .unwrap_or_else(|| panic!("{st:?}"));
        assert_eq!(recorded.text, "TSV", "{recorded:?}");
        assert_eq!(recorded.by, state::AnswerBy::Agent, "{recorded:?}");
        assert!(
            packet["questions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|q| q["id"] != "D1"),
            "{packet}"
        );
        assert!(
            !packet["instruction"]
                .as_str()
                .unwrap()
                .contains("kind agent-question"),
            "{packet}"
        );
    }

    #[test]
    fn a_scope_change_after_the_question_was_saved_is_stale() {
        let fixture = flow_fixture(
            "agent-question-scope-stale",
            json!([{
                "id":"D1","text":"Which format?","options":[
                    {"label":"CSV","effect":"Rows open in any spreadsheet."},
                    {"label":"TSV","effect":"Rows keep commas inside cells."}
                ],"recommended":"CSV","earlierAnswer":"TSV","scopeOnly":true,
                "askedByAgent":true,"reason":"Keeps rows portable."
            }]),
            json!({"questions":true,"approvalPage":true}),
            json!({}),
        );
        let folder = fixture._scratch.join(format!(
            ".adlc/changes/{}",
            state::folder_at(&fixture._scratch, &fixture.run)
        ));
        let path = folder.join("questions.json");
        let original = std::fs::read(&path).unwrap();
        let mut altered: Value = serde_json::from_slice(&original).unwrap();
        altered[0]["scopeOnly"] = json!(false);
        std::fs::write(&path, altered.to_string()).unwrap();
        let refused = fixture.engine.handle(&json!({
            "op":"confirm","session":"s-1","kind":"agent-question",
            "params":{"run":fixture.run,"question":"D1"},"reason":"Confirm the earlier choice"
        }));
        assert_eq!(
            refused["refusal"]["code"], "confirmation-stale",
            "{refused}"
        );
        assert!(refused.get("confirmPage").is_none(), "{refused}");
        let st = state::load(&fixture.repo.common_dir, &fixture.run).unwrap();
        assert!(
            !st.answers.iter().any(|a| a.question == "D1"),
            "{:?}",
            st.answers
        );
        std::fs::write(&path, original).unwrap();
    }
}
