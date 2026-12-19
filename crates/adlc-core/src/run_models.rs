//! Models that the owner names for one run (contract §7.2, "Models for one run").
//!
//! `start` takes the owner's words for the model of a work role. The core matches the words
//! with the model ids that the harness reports. A name that matches one id sets the role's
//! model for the run. Any other name waits for one owner question before the planner starts.
use crate::answer_choice::Chosen;
use crate::refusal::Refusal;
use crate::state::{Question, RunOverride};
use serde_json::{Map, Value};

/// The `start` field that holds the owner's words for each work role.
pub(crate) const FIELD: &str = "models";

/// The key of a name for which the owner named no role.
pub(crate) const ANY_ROLE: &str = "*";

/// The prefix of the core question about named models.
pub(crate) const PREFIX: &str = "model-";

/// The most model ids that the question offers for one name.
const MAX_CANDIDATES: usize = 5;

/// The longest name, in characters.
const MAX_WORDS: usize = 200;

/// The option that keeps the configured models.
const DEFAULT: &str = "default models";

/// One name from `start`: the role, or [`ANY_ROLE`], and the owner's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Named {
    pub role: String,
    pub words: String,
}

/// What `start` does with the names: the models that it sets now, and the question about the
/// others.
#[derive(Debug, Default)]
pub(crate) struct Placed {
    pub set: Vec<RunOverride>,
    pub question: Option<Question>,
}

/// The names that `start` read, and what it dropped. Models for one run are best effort, like
/// settings: a part that cannot apply is dropped and the run starts with the models config.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub named: Vec<Named>,
    /// Parts that the core could not read, for the run log only.
    pub unread: Vec<String>,
    /// Chat lines for names that the owner gave and that cannot apply.
    pub lines: Vec<String>,
}

/// The chat line for a name that keeps the models config.
pub(crate) fn kept(role: &str, why: &str) -> String {
    let key = if role == ANY_ROLE {
        FIELD.to_string()
    } else {
        format!("{FIELD}.{role}")
    };
    format!("This run: {key} keeps the models config: {why}.")
}

/// Reads the `models` field of `start`: an object from a work role, or `*`, to the owner's
/// words for the model. Nothing here refuses (contract §7.2, "Models for one run").
pub(crate) fn parse(obj: &Map<String, Value>) -> Parsed {
    let mut parsed = Parsed::default();
    let Some(value) = obj.get(FIELD).filter(|value| !value.is_null()) else {
        return parsed;
    };
    let Some(map) = value.as_object() else {
        parsed.unread.push("models is not an object".into());
        return parsed;
    };
    for (role, words) in map {
        if role != ANY_ROLE && !adlc_models::WORK_ROLES.contains(&role.as_str()) {
            parsed.unread.push(format!("models names the role {role}"));
            parsed.lines.push(kept(
                role,
                "only planner, builder and fixer take a model for one run",
            ));
            continue;
        }
        let Some(words) = words.as_str().map(str::trim).filter(|w| {
            !w.is_empty() && w.chars().count() <= MAX_WORDS && !w.chars().any(char::is_control)
        }) else {
            parsed.unread.push(format!(
                "models.{role} is not one line of at most {MAX_WORDS} characters"
            ));
            continue;
        };
        parsed.named.push(Named {
            role: role.clone(),
            words: words.to_string(),
        });
    }
    parsed
}

/// Lower-case ASCII letters and digits only.
fn squash(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The ids in `available` that `words` names. An id equal to the words, without case, is the
/// only match. Otherwise an id matches when each word of the owner's words, split at every
/// character that is not a letter or digit, is part of the id's letters and digits.
pub(crate) fn matches(words: &str, available: &[String]) -> Vec<String> {
    if let Some(id) = available.iter().find(|id| id.eq_ignore_ascii_case(words)) {
        return vec![id.clone()];
    }
    let parts: Vec<String> = words
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if parts.is_empty() {
        return vec![];
    }
    available
        .iter()
        .filter(|id| {
            let id = squash(id);
            parts.iter().all(|part| id.contains(part.as_str()))
        })
        .cloned()
        .collect()
}

/// Places each name. A name of a role that matches exactly one reported id sets that role's
/// model. Without a reported list, a family/name id sets the model as the owner wrote it.
/// Every other name goes into one question.
pub(crate) fn place(named: &[Named], available: &[String], step: &str) -> Placed {
    let mut placed = Placed::default();
    let mut open: Vec<(&Named, Vec<String>)> = Vec::new();
    for name in named {
        let found = if available.is_empty() {
            adlc_models::ModelId::parse(&name.words)
                .map(|id| vec![id.as_str().to_string()])
                .unwrap_or_default()
        } else {
            matches(&name.words, available)
        };
        match found.as_slice() {
            [id] if name.role != ANY_ROLE => placed.set.push(RunOverride {
                key: format!("models.{}", name.role),
                value: id.clone(),
                source: "start".into(),
                quote: Some(name.words.clone()),
                step: step.into(),
            }),
            _ => open.push((name, found)),
        }
    }
    if !open.is_empty() {
        placed.question = Some(question(&open, available.is_empty()));
    }
    placed
}

/// The one question about every name that `start` could not place.
fn question(open: &[(&Named, Vec<String>)], no_list: bool) -> Question {
    let mut lines = String::new();
    let mut options = Vec::new();
    let mut more = false;
    for (name, found) in open {
        let role = if name.role == ANY_ROLE {
            "no role named"
        } else {
            name.role.as_str()
        };
        let why = match found.len() {
            0 if no_list => "the harness reports no model list, and it is not a family/name id",
            0 => "no model of the harness matches it",
            1 => "it matches one model, but names no role",
            _ => "it matches several models",
        };
        lines.push_str(&format!("- \"{}\" ({role}): {why}\n", name.words));
        more |= found.len() > MAX_CANDIDATES;
        let roles: Vec<&str> = if name.role == ANY_ROLE {
            adlc_models::WORK_ROLES.to_vec()
        } else {
            vec![name.role.as_str()]
        };
        for id in found.iter().take(MAX_CANDIDATES) {
            for role in &roles {
                let option = format!("{role} {id}");
                if !options.contains(&option) {
                    options.push(option);
                }
            }
        }
    }
    let picks = options.len();
    options.extend([DEFAULT.to_string(), "stop".to_string()]);
    let id = format!("{PREFIX}{}", &crate::links::digest(&lines)[..8]);
    let pick = match picks {
        0 => String::new(),
        1 => "Reply with the role and model to use it. ".into(),
        _ => "Pick a role and model for each name; pick at most one model for a role. ".into(),
    };
    let other = if more || picks == 0 {
        " To use a model that is not listed, reply stop and start a new run with its exact id."
    } else {
        ""
    };
    Question {
        id,
        text: format!(
            "You named a model for this run that the core cannot place. The planner waits for your answer:\n{lines}{pick}Reply default models to keep the configured models, or stop to end the run.{other}"
        ),
        multiple: picks > 1,
        options,
        recommended: None,
        reason: None,
        ..Default::default()
    }
}

/// True for the core question about named models.
pub(crate) fn is_question(id: &str) -> bool {
    id.strip_prefix(PREFIX)
        .is_some_and(|rest| rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Turns the owner's picks into the recorded answer: `stop`, `default models`, or one line
/// `<role> <model id>` for each picked option.
pub(crate) fn resolve(question: &Question, text: &str) -> Result<Chosen, Refusal> {
    let options = &question.options;
    let not_an_answer = |message: String| {
        Refusal::new(
            "not-an-answer",
            message,
            format!(
                "Ask the owner again: {}. Only stop or default models stands alone, and a role takes one model. The question stays open.",
                options.join(", ")
            ),
        )
    };
    let picked: Vec<&str> = crate::answer_choice::picks(options, text.trim())
        .filter(|picked| question.multiple || picked.len() == 1)
        .ok_or_else(|| {
            not_an_answer(format!(
                "`{}` does not pick the options of {}.",
                text.trim(),
                question.id
            ))
        })?
        .into_iter()
        .map(|i| options[i].as_str())
        .collect();
    if picked.len() > 1 && (picked.contains(&"stop") || picked.contains(&DEFAULT)) {
        return Err(not_an_answer(format!(
            "`{}` mixes stop or default models with other options.",
            text.trim()
        )));
    }
    let mut roles = std::collections::BTreeSet::new();
    for option in &picked {
        if let Some((role, _)) = option.split_once(' ')
            && *option != DEFAULT
            && !roles.insert(role)
        {
            return Err(not_an_answer(format!(
                "`{}` picks two models for the {role}.",
                text.trim()
            )));
        }
    }
    let recorded = picked.join("\n");
    Ok(Chosen {
        reply: (text != recorded).then(|| text.to_string()),
        text: recorded,
    })
}

/// The models that a recorded answer sets, one for each picked role.
pub(crate) fn answered(text: &str, step: &str) -> Vec<RunOverride> {
    text.lines()
        .filter(|line| *line != DEFAULT && *line != "stop")
        .filter_map(|line| line.split_once(' '))
        .map(|(role, id)| RunOverride {
            key: format!("models.{role}"),
            value: id.to_string(),
            source: "answer".into(),
            quote: None,
            step: step.into(),
        })
        .collect()
}

/// Sets `set` on the run: a later value of a key replaces an earlier one.
pub(crate) fn apply(overrides: &mut Vec<RunOverride>, set: Vec<RunOverride>) {
    for new in set {
        overrides.retain(|old| old.key != new.key);
        overrides.push(new);
    }
}

/// The `run-overrides` entry of the closing statement: the settings that the owner set for
/// this run only, in the order that they took effect. A run without one has no entry.
pub(crate) fn evidence(
    repo: &crate::git::Repo,
    st: &crate::state::RunState,
) -> Result<Vec<adlc_evidence::EvidenceRef>, Refusal> {
    if st.overrides.is_empty() {
        return Ok(vec![]);
    }
    let record = serde_json::json!({"schema": "adlc.run-overrides/1", "overrides": st.overrides});
    let bytes = serde_json::to_vec(&record).expect("run overrides");
    Ok(vec![crate::statements::structured_evidence(
        &repo.top,
        &st.run,
        "run-overrides",
        &bytes,
    )?])
}

/// The chat line for each model that `start` set: the role's model before and after.
pub(crate) fn notices(repo: &crate::git::Repo, set: &[RunOverride]) -> Vec<String> {
    let Ok(config) = crate::models::load(&repo.top) else {
        return vec![];
    };
    set.iter()
        .filter_map(|o| {
            let role = adlc_models::Role::parse(o.key.strip_prefix("models.")?).ok()?;
            let before = adlc_models::resolve(&config, &role);
            Some(format!(
                "This run: {} (the {} model) changed from {} (the models config) to {} (your choice).",
                o.key,
                role.as_str(),
                before.model.as_str(),
                o.value
            ))
        })
        .collect()
}
