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
pub(crate) const MARKER: &str = "Agent-asked planner question";

pub(crate) fn marked(st: &RunState, q: &Question) -> bool {
    q.asked_by_agent
        || st
            .planning_questions
            .get(&q.id)
            .is_some_and(|first| first.asked_by_agent)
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
        || st.branch != repo.branch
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
        &adlc_ticket::program::Lookup::from_env(&repo.top),
    )
    .map_err(crate::planning::problems)?;
    let planned = adlc_ticket::plan::questions(&plan).map_err(crate::planning::problems)?;
    if q.options.is_empty()
        && q.recommended
            .as_deref()
            .is_some_and(|text| crate::remote_run::one_line(text) != text)
    {
        return Err(Refusal::new(
            "confirmation-content",
            "The earlier free-text choice contains hidden or line-break characters.",
            "Use a plain one-line choice in questions.json, then request the page again.",
        ));
    }
    if !planned.iter().any(|p| {
        p.id == q.id
            && p.text == q.text
            && p.options == q.options
            && p.effects == q.effects
            && p.recommended == q.recommended
            && p.reason == q.reason
            && p.asked_by_agent
    }) {
        return Err(stale());
    }
    Ok(q)
}

fn questions_digest(repo: &Repo, run: &str) -> Result<String, Refusal> {
    let path = repo.top.join(format!(".adlc/changes/{run}/questions.json"));
    let bytes = std::fs::read(path).map_err(|_| stale())?;
    Ok(adlc_evidence::sha256(&bytes))
}

pub(crate) fn prepare(repo: &Repo, st: &RunState, id: &str) -> Result<(Question, String), Refusal> {
    Ok((
        question(repo, st, id)?.clone(),
        questions_digest(repo, &st.run)?,
    ))
}

/// The page owns the control and the submit button. The browser submits its current value.
pub(crate) fn page(nonce: &str, run: &str, q: &Question) -> Value {
    let earlier = q.recommended.as_deref().unwrap_or_default();
    let shown = |text: &str| html_escape(&crate::remote_run::one_line(text));
    let controls = if q.options.is_empty() {
        format!(
            "<label>Your answer <input id=\"answer\" value=\"{}\"></label>",
            html_escape(earlier)
        )
    } else {
        q.options.iter().enumerate().map(|(i, option)| {
            let effect = q.effects.get(i).map_or("", String::as_str);
            format!("<label><input type=\"radio\" name=\"answer\" value=\"{}\"{}> {} <span>{}</span></label>", html_escape(option), if option == earlier { " checked" } else { "" }, shown(option), shown(effect))
        }).collect::<Vec<_>>().join("")
    };
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>body{{font:1rem sans-serif}}pre{{white-space:pre-wrap;font:inherit}}label{{display:block;margin:.6rem 0}}button{{margin:.5rem .5rem 0 0}}</style></head><body><pre>Confirmation C-{}

{}
Run: {}
Question {}: {}

Your earlier choice: {}
Why: {}
Only the answer you confirm here is recorded.</pre>{}<button id="confirm">{}</button><button id="cancel">{}</button><script>for(const button of document.querySelectorAll('button'))button.addEventListener('click',async()=>{{const input=document.querySelector('input[name=answer]:checked')||document.getElementById('answer');const data=button.id==='confirm'?{{button:button.textContent,answer:input?input.value:''}}:{{button:button.textContent}};await openchamber.submit(data,button.textContent);for(const b of document.querySelectorAll('button'))b.disabled=true}})</script></body></html>"#,
        html_escape(nonce),
        MARKER,
        shown(run),
        shown(&q.id),
        shown(&q.text),
        shown(earlier),
        shown(q.reason.as_deref().unwrap_or_default()),
        controls,
        YES,
        NO
    );
    json!({"action":"render.page","parameters":{"html":html,"title":"Owner confirmation","awaitAnswer":true}})
}

pub(crate) fn confirmed(
    repo: &Repo,
    pending: &Value,
    answerer: &str,
    answer: &str,
) -> Result<Value, Refusal> {
    let run = pending["run"].as_str().ok_or_else(stale)?;
    let id = pending["params"]["question"].as_str().ok_or_else(stale)?;
    let engine = crate::cli::engine_for(repo.top.clone())?;
    let mut check = |st: &RunState| {
        if !confirm::allowed_session(repo, pending, answerer)
            || pending["snapshot"].as_str() != Some(confirm::state_digest(st).as_str())
            || pending["binding"].as_str() != Some(questions_digest(repo, run)?.as_str())
        {
            return Err(stale());
        }
        let q = question(repo, st, id)?;
        if answer.trim().is_empty()
            || (!q.options.is_empty() && !q.options.iter().any(|o| o == answer))
        {
            return Err(Refusal::new(
                "confirmation-invalid",
                "The page answer is not an offered option.",
                "Request the page again and choose an answer.",
            ));
        }
        confirm::check_generation(repo, pending)
    };
    let request = json!({"op":"answer","session":answerer,"run":run,"question":id,"source":"confirmation-page"});
    let mut result = engine.remote_answer(repo, run, id, answer, &mut check, &request)?;
    result["text"] =
        json!("The owner's answer was recorded from the confirmation page. Call next.");
    Ok(result)
}
