//! Page-bound answers to questions marked as previously asked by the agent.
use crate::{
    confirm::{self, html_escape},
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

/// The answers that the run's agent reported, as the plan approval and the packet list them.
/// Empty when the agent answered nothing.
pub(crate) fn notice(st: &RunState) -> String {
    let lines: Vec<String> = st
        .answers
        .iter()
        .filter(|a| a.by == state::AnswerBy::Agent)
        .map(|a| {
            format!(
                "- {}: {} (reported by the agent, not confirmed by the owner)",
                a.question,
                crate::remote_run::one_line(&a.text)
            )
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("\n\n#### Answered by the agent\n{}", lines.join("\n"))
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
    let path = repo
        .top
        .join(format!(".adlc/changes/{folder}/questions.json"));
    let bytes = std::fs::read(path).map_err(|_| stale())?;
    Ok(adlc_evidence::sha256(&bytes))
}

pub(crate) fn prepare(repo: &Repo, st: &RunState, id: &str) -> Result<(Question, String), Refusal> {
    Ok((
        question(repo, st, id)?.clone(),
        questions_digest(repo, &st.run)?,
    ))
}

/// A JavaScript string literal that cannot end its enclosing script element.
fn script_string(text: &str) -> String {
    let json = serde_json::to_string(text).expect("text serializes");
    let mut safe = String::new();
    for c in json.chars() {
        if c == '<' || c == '>' || c == '&' || !c.is_ascii() {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                use std::fmt::Write;
                write!(safe, "\\u{unit:04x}").expect("writing to a string succeeds");
            }
        } else {
            safe.push(c);
        }
    }
    safe
}

/// The page owns its choices, other answer and conditions. A click sends their values.
pub(crate) fn page(nonce: &str, run: &str, q: &Question) -> Value {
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
    let earlier_is_option = !earlier_labels.is_empty()
        && earlier_labels
            .iter()
            .all(|label| q.options.iter().any(|option| option == label));
    let kind = if q.multiple { "checkbox" } else { "radio" };
    let shown = |text: &str| html_escape(&crate::remote_run::one_line(text));
    let reason = shown(q.reason.as_deref().unwrap_or_default());
    let rationale = if q.earlier_answer.is_some() && q.recommended.as_deref() != Some(earlier) {
        let label = if q.scope_only {
            "Smallest scope"
        } else {
            "Planner recommendation"
        };
        format!(
            "{label}: {}\nWhy: {reason}",
            shown(q.recommended.as_deref().unwrap_or_default())
        )
    } else {
        format!("Why: {reason}")
    };
    let controls = if q.options.is_empty() {
        "<label>Your answer <textarea id=\"answer\" aria-label=\"Your answer\" rows=\"4\"></textarea></label>".to_string()
    } else {
        let mut controls = q.options.iter().enumerate().map(|(i, option)| {
            let effect = q.effects.get(i).map_or("", String::as_str);
            format!("<label><input type=\"{kind}\" name=\"answer\" value=\"{i}\"{} aria-label=\"{}\"> {} <span>{}</span></label>", if earlier_is_option && earlier_labels.contains(&option.as_str()) { " checked" } else { "" }, shown(option), shown(option), shown(effect))
        }).collect::<Vec<_>>().join("");
        controls.push_str(&format!("<label><input type=\"{kind}\" name=\"answer\" value=\"other\"{} aria-label=\"Other answer\"> Other answer</label><label>Other answer <textarea id=\"answer\" aria-label=\"Other answer\" rows=\"3\"></textarea></label>", if earlier_is_option { "" } else { " checked" }));
        controls
    };
    let initial = script_string(if earlier_is_option { "" } else { earlier });
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>body{{font:1rem sans-serif}}pre{{white-space:pre-wrap;font:inherit}}label{{display:block;margin:.6rem 0}}textarea{{display:block;max-width:100%;width:100%;box-sizing:border-box}}button{{margin:.5rem .5rem 0 0}}</style></head><body><!--{}--><pre>Confirmation C-{}

{}
Run: {}
Question {}: {}

{}: {}
{}
Only the answer and conditions you confirm here are recorded.</pre>{}<label>Conditions or notes <textarea id="condition" aria-label="Conditions or notes" rows="3"></textarea></label><button id="confirm">{}</button><button id="cancel">{}</button><script>const initial={};const input=document.getElementById('answer');input.value=initial;const other=document.querySelector('input[name=answer][value=other]');let edited=false;input.addEventListener('input',()=>{{edited=true;if(other)other.checked=true}});for(const button of document.querySelectorAll('button'))button.addEventListener('click',async()=>{{let data={{button:button.textContent}};if(button.id==='confirm'){{const selected=[...document.querySelectorAll('input[name=answer]:checked')];data.condition=document.getElementById('condition').value;if(selected.length&&!selected.some(s=>s.value==='other')){{data.choice='option';data.index=selected.map(s=>s.value).join(',')}}else{{data.choice='text';data.answer=edited?input.value:initial}}}}await openchamber.submit(data,button.textContent);for(const b of document.querySelectorAll('button'))b.disabled=true}})</script></body></html>"#,
        MARKER,
        html_escape(nonce),
        HEADING,
        shown(run),
        shown(&q.id),
        shown(&q.text),
        REPORTED_EARLIER,
        shown(earlier),
        rationale,
        controls,
        YES,
        NO,
        initial
    );
    json!({"action":"render.page","parameters":{"html":html,"title":"Owner confirmation","awaitAnswer":true}})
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
pub(crate) fn form(text: &str, q: &Question) -> Value {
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
    options.push(json!({"label": NO, "description": "Records nothing. The run keeps waiting."}));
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
    let engine = crate::cli::engine_for(repo.top.clone())?;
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
    result["text"] = json!("The owner's answer was recorded from the confirmation. Call next.");
    Ok(result)
}
