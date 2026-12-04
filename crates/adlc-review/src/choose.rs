//! Path and size rules for reviewers, evaluated once at review start.
use crate::{
    Result,
    config::{self, Settings},
};
use adlc_paths::glob::matches;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Choice {
    pub reviewer: String,
    pub reasons: Vec<Reason>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "lowercase")]
pub enum Reason {
    Signal {
        signal: String,
    },
    Listed,
    #[serde(rename = "approved-test")]
    ApprovedTest,
    #[serde(rename = "mutation-explanation")]
    MutationExplanation,
    Path {
        rule: String,
        source: String,
        path: String,
    },
    Size {
        rule: String,
        count: usize,
        source: String,
    },
}

pub fn by_rules(
    paths: &[String],
    listed: &[String],
    signals: &[String],
    base: &Settings,
    working: &Settings,
) -> Result<Vec<Choice>> {
    if listed
        .iter()
        .any(|id| !crate::reviewers::all().iter().any(|s| &s.id == id))
    {
        return Err("Unknown reviewer. Restore the run reviewer list and retry done.".into());
    }
    let paths = paths
        .iter()
        .filter(|p| !adlc_signals::ignored(p))
        .collect::<BTreeSet<_>>();
    let modules = paths
        .iter()
        .map(|p| p.split_once('/').map_or("", |(first, _)| first))
        .collect::<BTreeSet<_>>()
        .len();
    let mut choices = vec![];
    for spec in crate::reviewers::all() {
        let mut reasons = vec![];
        if listed.contains(&spec.id) {
            reasons.extend(
                spec.signals
                    .iter()
                    .filter(|s| signals.contains(s))
                    .map(|s| Reason::Signal { signal: s.clone() }),
            );
            if reasons.is_empty() {
                reasons.push(Reason::Listed);
            }
        }
        if let Some(when) = &spec.when {
            let base_rules = base.reviewers.get(&spec.id);
            let working_rules = working.reviewers.get(&spec.id);
            for (source, rules) in [
                ("built-in", when.paths.as_slice()),
                ("base", base_rules.map_or(&[], |r| r.paths.as_slice())),
                ("working", working_rules.map_or(&[], |r| r.paths.as_slice())),
            ] {
                for rule in rules {
                    if let Some(path) = paths.iter().find(|p| {
                        if source == "built-in" {
                            matches(rule, &p.to_ascii_lowercase())
                        } else {
                            matches(rule, p)
                        }
                    }) {
                        reasons.push(Reason::Path {
                            rule: rule.clone(),
                            source: source.into(),
                            path: (*path).clone(),
                        });
                    }
                }
            }
            for (rule, default, b, w, count) in [
                (
                    "files",
                    when.files,
                    base_rules.and_then(|r| r.files),
                    working_rules.and_then(|r| r.files),
                    paths.len(),
                ),
                (
                    "modules",
                    when.modules,
                    base_rules.and_then(|r| r.modules),
                    working_rules.and_then(|r| r.modules),
                    modules,
                ),
            ] {
                if let Some(default) = default {
                    let limit = b.unwrap_or(default).min(w.unwrap_or(default));
                    if count as u64 > limit {
                        let source = if b == Some(limit) {
                            "base"
                        } else if w == Some(limit) {
                            "working"
                        } else {
                            "built-in"
                        };
                        reasons.push(Reason::Size {
                            rule: rule.into(),
                            count,
                            source: source.into(),
                        });
                    }
                }
            }
        }
        if !reasons.is_empty() {
            choices.push(Choice {
                reviewer: spec.id.clone(),
                reasons,
            });
        }
    }
    Ok(choices)
}
pub fn choose(
    top: &Path,
    base: &str,
    tree: &str,
    listed: &[String],
    signals: &[String],
) -> Result<Vec<Choice>> {
    let base_config = config::at_tree(top, base, "base")?;
    let working_config = config::at_tree(top, tree, "working tree")?;
    let paths = crate::snapshot::paths(top, base, tree)?;
    by_rules(&paths, listed, signals, &base_config, &working_config)
}

/// The reviewers that the diff of a fix chooses, from `from` to `fixed`:
///
/// - each reviewer of a signal that the diff rules raise on that diff, or cannot decide,
/// - each reviewer that a path or size rule chooses for that diff.
///
/// The signal rules and the reviewer rules come from the run `base`, so a fix cannot turn
/// them off. The working rules of `fixed` can only add reviewers. `fixed_commit` is a commit of
/// the tree `fixed`, which the signal rules read.
pub fn for_fix(
    top: &Path,
    base: &str,
    from: &str,
    fixed: &str,
    fixed_commit: &str,
) -> Result<Vec<String>> {
    let config = crate::packet::base_text(top, base, ".adlc/config.json")?;
    let rules = adlc_signals::RepoRules::from_config_json(config.as_deref()).map_err(|error| {
        format!(
            "{} Fix .adlc/config.json on the base branch and start a new run.",
            error.message
        )
    })?;
    let diff = adlc_signals::diff_between(top, from, fixed_commit).map_err(|error| {
        format!("Cannot read the diff of the fix to choose its reviewers: {error}. Check git and retry done.")
    })?;
    let outcome = adlc_signals::diff_rules(&diff, &rules);
    let signals: BTreeSet<&str> = outcome
        .raised
        .iter()
        .map(|signal| signal.id.as_str())
        .chain(outcome.undecided.iter().map(|open| open.id.as_str()))
        .collect();
    let mut reviewers: BTreeSet<String> = crate::reviewers::all()
        .iter()
        .filter(|spec| spec.signals.iter().any(|id| signals.contains(id.as_str())))
        .map(|spec| spec.id.clone())
        .collect();
    let paths = crate::snapshot::paths(top, from, fixed)?;
    let base_config = config::at_tree(top, base, "base")?;
    let working_config = config::at_tree(top, fixed, "working tree")?;
    reviewers.extend(
        by_rules(&paths, &[], &[], &base_config, &working_config)?
            .into_iter()
            .map(|choice| choice.reviewer),
    );
    Ok(reviewers.into_iter().collect())
}

/// Add the tests reviewer when a changed path has an approved reason.
pub fn include_approved_tests(
    top: &Path,
    base: &str,
    tree: &str,
    choices: &mut Vec<Choice>,
    paths: &[String],
    plan: &adlc_ticket::approval::Covered,
) -> Result<()> {
    let approved: Vec<_> = plan.changed_test_paths().map(str::to_owned).collect();
    let exact = paths.iter().any(|path| approved.contains(path));
    let candidate = if !exact && !approved.is_empty() {
        let present = crate::snapshot::present_paths(top, tree, &approved)?;
        if approved.iter().any(|path| !present.contains(path)) {
            let packs = adlc_packs::manifest::builtin().map_err(|e| e.to_string())?;
            crate::snapshot::added_paths(top, base, tree)?
                .iter()
                .any(|path| packs.iter().any(|pack| pack.is_test(path)))
        } else {
            false
        }
    } else {
        false
    };
    if !exact && !candidate {
        return Ok(());
    }
    if let Some(choice) = choices.iter_mut().find(|choice| choice.reviewer == "tests") {
        choice.reasons.push(Reason::ApprovedTest);
    } else {
        choices.push(Choice {
            reviewer: "tests".into(),
            reasons: vec![Reason::ApprovedTest],
        });
        choices.sort_by(|a, b| a.reviewer.cmp(&b.reviewer));
    }
    Ok(())
}

/// Add the tests reviewer when the last passing mutation accepted a survivor on a written
/// reason. The reviewer judges each reason.
pub fn include_mutation_explanations(top: &Path, run: &str, choices: &mut Vec<Choice>) {
    if crate::packet::mutation_explanations(top, run).is_empty() {
        return;
    }
    if let Some(choice) = choices.iter_mut().find(|choice| choice.reviewer == "tests") {
        choice.reasons.push(Reason::MutationExplanation);
    } else {
        choices.push(Choice {
            reviewer: "tests".into(),
            reasons: vec![Reason::MutationExplanation],
        });
        choices.sort_by(|a, b| a.reviewer.cmp(&b.reviewer));
    }
}

pub fn reply(v: &Value) -> Value {
    let strings = |key: &str| -> Vec<String> {
        v[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
    };
    let signals = strings("signals");
    let listed = crate::reviewers::all()
        .iter()
        .filter(|s| s.signals.iter().any(|s| signals.contains(s)))
        .map(|s| s.id.clone())
        .collect::<Vec<_>>();
    let result = (|| {
        let base = config::parse(v.get("baseConfig").unwrap_or(&json!({})))?;
        let working = config::parse(v.get("config").unwrap_or(&json!({})))?;
        by_rules(&strings("paths"), &listed, &signals, &base, &working)
    })();
    match result {
        Ok(choices) => {
            let mut reply = json!({"id":v["id"],"reviewers":choices.iter().map(|c| &c.reviewer).collect::<Vec<_>>(),"choices":choices});
            if v["config"].get("models").is_some() {
                let Ok(config) = adlc_models::ModelsConfig::from_config_json(
                    v.get("config").map(Value::to_string).as_deref(),
                ) else {
                    return json!({"id":v["id"],"error":"config-invalid"});
                };
                let builder = adlc_models::resolve(&config, &adlc_models::Role::Builder);
                let models: serde_json::Map<String, Value> = choices
                    .iter()
                    .map(|choice| {
                        let resolution = adlc_models::resolve_reviewer(
                            &config,
                            &adlc_models::Role::Reviewer(choice.reviewer.clone()),
                            &builder,
                        );
                        (choice.reviewer.clone(), json!({"model":resolution.model.as_str(),"note":resolution.note,"sameFamily":resolution.same_family}))
                    })
                    .collect();
                reply["models"] = json!(models);
            }
            reply
        }
        Err(_) => json!({"id":v["id"],"error":"config-invalid"}),
    }
}
