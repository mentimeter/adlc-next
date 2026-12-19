//! Models that the owner names for one run (contract §7.2, "Models for one run").
//!
//! `start` takes the owner's words for the model of a work role. The core matches the words
//! with the model ids that the harness reports and picks the best match itself, without a
//! question. Words without a role set the planner.
use crate::answer_choice::Chosen;
use crate::refusal::Refusal;
use crate::state::{Question, RunOverride};
use serde_json::{Map, Value};

/// The `start` field that holds the owner's words for each work role.
pub(crate) const FIELD: &str = "models";

/// The key of a name for which the owner named no role.
pub(crate) const ANY_ROLE: &str = "*";

/// The prefix of the core question about named models. Only older runs asked it.
pub(crate) const PREFIX: &str = "model-";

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

/// The names that `start` read, and what it dropped. Models for one run are best effort, like
/// settings: a part that cannot apply is dropped and the run starts with the models config.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub named: Vec<Named>,
    /// Parts that the core could not use, for the run log only.
    pub unread: Vec<String>,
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
    // Words without a role set the planner, unless the planner has its own words.
    let planner = parsed.named.iter().any(|n| n.role == "planner");
    parsed.named.retain_mut(|n| {
        if n.role != ANY_ROLE {
            return true;
        }
        if planner {
            parsed
                .unread
                .push("models names no role, and the planner has its own words".into());
            return false;
        }
        n.role = "planner".into();
        true
    });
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

/// Places each name: the models that it sets, and why the others keep the models config, for
/// the run log. A name sets the best of the reported ids that it matches (see [`best`]).
/// Without a reported list, a family/name id sets the model as the owner wrote it.
pub(crate) fn place(
    named: &[Named],
    available: &[String],
    step: &str,
) -> (Vec<RunOverride>, Vec<String>) {
    let mut set = Vec::new();
    let mut unread = Vec::new();
    for name in named {
        let found = if available.is_empty() {
            adlc_models::ModelId::parse(&name.words)
                .map(|id| vec![id.as_str().to_string()])
                .unwrap_or_default()
        } else {
            matches(&name.words, available)
        };
        match best(&found) {
            Some(id) => set.push(RunOverride {
                key: format!("models.{}", name.role),
                value: id,
                source: "start".into(),
                quote: Some(name.words.clone()),
                step: step.into(),
            }),
            None => unread.push(format!(
                "models.{} matches no model of the harness",
                name.role
            )),
        }
    }
    (set, unread)
}

/// Words in a model name that mark a fast variant.
const FAST: &[&str] = &["fast", "flash", "lite", "instant", "nano"];

/// Words in a model name that mark a small variant: not fast, but below the full model.
const SMALL: &[&str] = &["mini"];

/// The tier of `id`: 0 for a full model, 1 for a small variant, 2 for a fast variant.
fn tier(id: &str) -> u8 {
    let name = id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase();
    let has = |words: &[&str]| {
        name.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| words.contains(&word))
    };
    if has(FAST) {
        2
    } else if has(SMALL) {
        1
    } else {
        0
    }
}

/// The numbers in the name part of `id`, in order, such as `[4, 5]` for `opus-4-5`.
fn version(id: &str) -> Vec<u64> {
    id.rsplit('/')
        .next()
        .unwrap_or(id)
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// The best of the matching ids: a full model before a small variant, a small variant before a
/// fast one, then the latest version, then the shortest name.
pub(crate) fn best(found: &[String]) -> Option<String> {
    let top = found.iter().map(|id| tier(id)).min()?;
    found
        .iter()
        .filter(|id| tier(id) == top)
        .max_by(|a, b| {
            version(a)
                .cmp(&version(b))
                .then(b.len().cmp(&a.len()))
                .then(b.cmp(a))
        })
        .cloned()
}

/// True for the core question about named models, which only older runs asked.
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

/// The one chat line for the models that `start` set, or `None` when it set none.
pub(crate) fn notice(set: &[RunOverride]) -> Option<String> {
    let parts: Vec<String> = adlc_models::WORK_ROLES
        .iter()
        .filter_map(|role| {
            let o = set
                .iter()
                .find(|o| o.key.strip_prefix("models.") == Some(role))?;
            Some(format!("the {role} uses {}", o.value))
        })
        .collect();
    (!parts.is_empty()).then(|| format!("This run: {}.", parts.join("; ")))
}
