//! The agent's model family proposal for `init` (contract §11.1, "Agent proposals").
//!
//! The agent reports the models that it can reach and the families that the owner wants.
//! The core checks them and proposes `models.families`. It never proposes an exact model id.

use adlc_models::{ModelId, ModelsConfig, Strength};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// What one allowed family means for review and approval (contract §7.4).
pub fn one_family_effects(family: &str) -> String {
    format!(
        "only one family ({family}) is allowed: reviewers stay in the builder's family, so each review statement records reviewer-other-family as missing, and the approver has no other family, so a person decides each approval"
    )
}

/// The `init` line that asks the agent for model families.
pub fn agent_line() -> String {
    "agent: models: this repository sets no models.families. Find the models that you can reach as family/name ids from your harness models list or your gateway, never from your memory. Ask the owner which families they want or can use when you cannot tell. Write {\"available\": [...], \"families\": [...]} to a file and run adlc-next init --agent-models <file>; otherwise propose nothing".into()
}

/// The proposal and the lines that `init` prints for the agent's answer.
#[derive(Debug, Default)]
pub struct Proposals {
    /// The `models.families` list to write on `--apply-proposals`.
    pub families: Option<Vec<String>>,
    /// The proposal line, or the refusals.
    pub lines: Vec<String>,
}

const NEXT: &str = "write {\"available\": [...], \"families\": [...]} with valid entries, then run adlc-next init --agent-models <file> again.";

fn refused_file(why: &str) -> String {
    format!("agent proposals: refused: {why} Fix: {NEXT}")
}

fn refused_family(index: usize, why: &str, next: &str) -> String {
    format!("agent proposal {index}: refused: {why} Fix: {next}")
}

/// Checks the text of an `--agent-models` file against the repository config `config`.
pub fn proposals(config: &Value, text: &str) -> Proposals {
    let mut result = Proposals::default();
    let object = match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => object,
        Ok(_) => {
            result
                .lines
                .push(refused_file("the file must hold a JSON object."));
            return result;
        }
        Err(error) => {
            result
                .lines
                .push(refused_file(&format!("invalid JSON: {error}.")));
            return result;
        }
    };
    let (Some(available), Some(families), 2) = (
        object.get("available"),
        object.get("families"),
        object.len(),
    ) else {
        result.lines.push(refused_file(
            "the file must hold only an available list and a families list.",
        ));
        return result;
    };
    let mut ids = BTreeSet::new();
    for id in available.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        match id.as_str().map(ModelId::parse) {
            Some(Ok(id)) => {
                ids.insert(id.as_str().to_string());
            }
            _ => {
                result.lines.push(refused_file(&format!(
                    "available must list family/name model ids, and {id} is not one."
                )));
                return result;
            }
        }
    }
    if !available.is_array() {
        result
            .lines
            .push(refused_file("available must be a list of model ids."));
        return result;
    }
    let Some(listed) = families.as_array().filter(|list| !list.is_empty()) else {
        result.lines.push(refused_file(
            "families must be a nonempty list of family names, such as [\"anthropic\"].",
        ));
        return result;
    };
    let mut valid: Vec<String> = Vec::new();
    for (index, family) in listed.iter().enumerate() {
        let name = family.as_str().filter(|name| {
            !name.is_empty()
                && !name
                    .chars()
                    .any(|c| c == '/' || c.is_whitespace() || c.is_control())
        });
        let Some(name) = name else {
            result.lines.push(refused_family(
                index,
                &format!(
                    "{family} is not a family name; a family is the text before the slash of a model id, such as anthropic."
                ),
                "list family names such as anthropic, without a slash, then run adlc-next init --agent-models <file> again.",
            ));
            continue;
        };
        if valid.iter().any(|seen| seen == name) {
            result.lines.push(refused_family(
                index,
                &format!("the family `{name}` is listed twice."),
                "list each family once, then run adlc-next init --agent-models <file> again.",
            ));
            continue;
        }
        let prefix = format!("{name}/");
        if !ids.iter().any(|id| id.starts_with(&prefix)) {
            result.lines.push(refused_family(
                index,
                &format!("no model of the family `{name}` is in available."),
                &format!(
                    "ask the owner for another family, or list the {name}/ models that you can reach in available, from the harness models list or the gateway, then run adlc-next init --agent-models <file> again."
                ),
            ));
            continue;
        }
        valid.push(name.to_string());
    }
    if !result.lines.is_empty() {
        return result;
    }
    let without = {
        let mut config = config.clone();
        if let Some(models) = config.get_mut("models").and_then(Value::as_object_mut) {
            models.remove("families");
        }
        config
    };
    let strengths = ModelsConfig::from_config_json(Some(&without.to_string()))
        .unwrap_or_else(|_| ModelsConfig::builtin());
    for strength in [Strength::Cheap, Strength::Mid, Strength::Frontier] {
        let wanted: Vec<&str> = strengths
            .strength_models(strength)
            .iter()
            .filter(|model| valid.iter().any(|family| family == model.family()))
            .map(ModelId::as_str)
            .collect();
        if !wanted.first().is_some_and(|model| ids.contains(*model)) {
            let name = strength.as_str();
            result.lines.push(refused_file(&format!(
                "the first model of the {name} strength for these families is not in available, and roles resolve to that model. The {name} strength lists {} for these families.",
                if wanted.is_empty() {
                    "no model".to_string()
                } else {
                    wanted.join(", ")
                }
            )));
        }
    }
    if !result.lines.is_empty() {
        return result;
    }
    let mut candidate = config.clone();
    if !candidate.is_object() {
        candidate = json!({});
    }
    let models = candidate
        .as_object_mut()
        .expect("an object")
        .entry("models")
        .or_insert_with(|| json!({}));
    if let Some(models) = models.as_object_mut() {
        models.insert("families".into(), json!(valid));
    }
    if let Err(error) = ModelsConfig::from_config_json(Some(&candidate.to_string())) {
        result.lines.push(format!(
            "agent proposals: refused: the families conflict with the models section. {error} Fix: choose families that include the pinned models, or change the pin in .adlc/config.json, then run adlc-next init --agent-models <file> again."
        ));
        return result;
    }
    let current = config
        .get("models")
        .and_then(|models| models.get("families"))
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect::<Vec<_>>());
    if current.as_deref()
        == Some(
            valid
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice(),
        )
    {
        return result;
    }
    let effect = if valid.len() == 1 && !strengths.is_virtual_prefix(&valid[0]) {
        format!("{}; ", one_family_effects(&valid[0]))
    } else {
        String::new()
    };
    result.lines.push(format!(
        "proposal: models.families = {} (from the agent's models file; {effect}review and apply; not written)",
        json!(valid)
    ));
    result.families = Some(valid);
    result
}
