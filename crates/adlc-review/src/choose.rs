//! Path and signal rules for reviewers, evaluated once at review start.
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
    #[serde(rename = "preserved-behaviour")]
    PreservedBehaviour,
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

/// `practice` holds the ids of the reviewers that the practices of the run base's packs add
/// (contract §11.2, "The `review` section"). A practice reviewer is chosen by its signal, or
/// because the run lists it, and by no path rule.
pub fn by_rules(
    paths: &[String],
    listed: &[String],
    signals: &[String],
    practice: &[String],
    base: &Settings,
    working: &Settings,
) -> Result<Vec<Choice>> {
    if listed
        .iter()
        .any(|id| !crate::reviewers::all().iter().any(|s| &s.id == id) && !practice.contains(id))
    {
        return Err("Unknown reviewer. Restore the run reviewer list and retry done.".into());
    }
    let paths = paths
        .iter()
        .filter(|p| !adlc_signals::ignored(p))
        .collect::<BTreeSet<_>>();
    let mut choices = vec![];
    for spec in crate::reviewers::all() {
        let mut reasons = spec
            .signals
            .iter()
            .filter(|s| signals.contains(s))
            .map(|s| Reason::Signal { signal: s.clone() })
            .collect::<Vec<_>>();
        if listed.contains(&spec.id) && reasons.is_empty() {
            reasons.push(Reason::Listed);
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
        }
        if !reasons.is_empty() {
            choices.push(Choice {
                reviewer: spec.id.clone(),
                reasons,
            });
        }
    }
    for id in practice {
        let signal = practice_signal(id);
        let mut reasons = vec![];
        if signals.contains(&signal) {
            reasons.push(Reason::Signal { signal });
        } else if listed.contains(id) {
            reasons.push(Reason::Listed);
        }
        if !reasons.is_empty() {
            choices.push(Choice {
                reviewer: id.clone(),
                reasons,
            });
        }
    }
    choices.sort_by(|a, b| a.reviewer.cmp(&b.reviewer));
    Ok(choices)
}
/// The signal that adds the practice reviewer `id`: `<pack>.<practice>` is the reviewer of the
/// signal `repository/<pack>/<practice>`.
fn practice_signal(id: &str) -> String {
    let (pack, practice) = id.split_once('.').unwrap_or((id, ""));
    format!("repository/{pack}/{practice}")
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
    let practice = practice_ids(top, base)?;
    by_rules(
        &paths,
        listed,
        signals,
        &practice,
        &base_config,
        &working_config,
    )
}

/// The ids of the reviewers that the practices of the packs at `base` add.
pub fn practice_ids(top: &Path, base: &str) -> Result<Vec<String>> {
    let choice = crate::external::base_choice(top, base)?
        .map_err(|e| format!("{} {}", e.message, e.next))?;
    Ok(crate::external::practice_reviewers(&choice.external)
        .into_iter()
        .map(|reviewer| reviewer.id)
        .collect())
}

/// The reviewers that the diff of a fix chooses, from `from` to `fixed`:
///
/// - each reviewer of a signal that the diff rules raise on that diff, or cannot decide,
/// - each reviewer that a path rule chooses for that diff.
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
    let mut diff = adlc_signals::diff_between(top, from, fixed_commit).map_err(|error| {
        format!("Cannot read the diff of the fix to choose its reviewers: {error}. Check git and retry done.")
    })?;
    let mut outcome = adlc_signals::diff_rules(&diff, &rules);
    adlc_signals::mark_generated(top, base, &mut diff);
    let manifests = adlc_signals::manifests(top, from, &diff);
    let packs = adlc_pack_model::manifest::builtin().map_err(|e| e.to_string())?;
    outcome.raised.extend(adlc_signals::wide_signals(
        &diff,
        &rules,
        &|path| packs.iter().any(|pack| pack.is_test(path)),
        manifests.as_ref(),
    ));
    let signals: BTreeSet<&str> = outcome
        .raised
        .iter()
        .map(|signal| signal.id.as_str())
        .chain(outcome.undecided.iter().map(|open| open.id.as_str()))
        .collect();
    // The practices of the base's packs apply to the fix as they apply to the whole change: their
    // paths, changed lines and built-in signals raise their signals, and each adds its reviewer.
    let practice = practice_ids(top, base)?;
    let practice_signals: Vec<String> = if practice.is_empty() {
        Vec::new()
    } else {
        let choice = crate::external::base_choice(top, base)?
            .map_err(|e| format!("{} {}", e.message, e.next))?;
        let rules = adlc_packs::practice_rules::rules_of(&choice.external, str::to_owned);
        let present: Vec<(String, adlc_signals::Source)> = signals
            .iter()
            .map(|id| ((*id).to_owned(), adlc_signals::Source::Diff))
            .collect();
        let mut raised = adlc_signals::practice::at_diff(&rules, &diff).raised;
        raised.extend(adlc_signals::practice::from_signals(&rules, &present));
        raised.into_iter().map(|signal| signal.id).collect()
    };
    let mut reviewers: BTreeSet<String> = crate::reviewers::all()
        .iter()
        .filter(|spec| spec.signals.iter().any(|id| signals.contains(id.as_str())))
        .map(|spec| spec.id.clone())
        .collect();
    let paths = crate::snapshot::paths(top, from, fixed)?;
    let base_config = config::at_tree(top, base, "base")?;
    let working_config = config::at_tree(top, fixed, "working tree")?;
    reviewers.extend(
        by_rules(
            &paths,
            &[],
            &practice_signals,
            &practice,
            &base_config,
            &working_config,
        )?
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
            let packs = adlc_pack_model::manifest::builtin().map_err(|e| e.to_string())?;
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

/// Whether ADLC ignores the approved plan's preserved-behaviour no-new-test claim because
/// the plan or the recorded change updates existing tests.
pub fn kept_behaviours_ignored(
    top: &Path,
    run_dir: &Path,
    folder: &str,
    plan: &adlc_ticket::approval::Covered,
) -> bool {
    let Some(work) = plan.retroactive.as_ref() else {
        return false;
    };
    let (Some(base), Some(recorded)) = (work["base"].as_str(), work["head"].as_str()) else {
        return false;
    };
    let Ok(packs) = adlc_pack_model::manifest::builtin() else {
        return false;
    };
    let data = adlc_packs::test_data::TestData::of_run(top, run_dir);
    let plan_changes_tests = plan
        .changed_tests
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    adlc_packs::existing_test_change::preserved_route_ignored_in_change(
        top,
        base,
        recorded,
        folder,
        plan_changes_tests,
        packs,
        &data,
    )
    .is_some()
}

/// Add the tests reviewer when a retroactive plan uses the preserved-behaviour no-new-test
/// route: a nonblank `- No new test:` reason and at least one `- Keeps:` behaviour.
pub fn include_kept_behaviours(
    plan: &adlc_ticket::approval::Covered,
    ignored: bool,
    choices: &mut Vec<Choice>,
) {
    if ignored
        || plan.retroactive.is_none()
        || adlc_ticket::spec::no_new_test_reason_in_section(&plan.behavior_choices).is_none()
        || adlc_ticket::spec::kept_behaviour_lines_in_section(&plan.behavior_choices).is_empty()
    {
        return;
    }
    if let Some(choice) = choices.iter_mut().find(|choice| choice.reviewer == "tests") {
        if !choice
            .reasons
            .iter()
            .any(|reason| matches!(reason, Reason::PreservedBehaviour))
        {
            choice.reasons.push(Reason::PreservedBehaviour);
        }
    } else {
        choices.push(Choice {
            reviewer: "tests".into(),
            reasons: vec![Reason::PreservedBehaviour],
        });
        choices.sort_by(|a, b| a.reviewer.cmp(&b.reviewer));
    }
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
    let listed = strings("listed");
    let result = (|| {
        let base = config::parse(v.get("baseConfig").unwrap_or(&json!({})))?;
        let working = config::parse(v.get("config").unwrap_or(&json!({})))?;
        by_rules(&strings("paths"), &listed, &signals, &[], &base, &working)
    })();
    match result {
        Ok(choices) => {
            let mut reply = json!({"id":v["id"],"reviewers":choices.iter().map(|c| &c.reviewer).collect::<Vec<_>>(),"choices":choices});
            if v["config"].get("models").is_some() {
                let Ok(mut config) = adlc_models::ModelsConfig::from_config_json(
                    v.get("config").map(Value::to_string).as_deref(),
                ) else {
                    return json!({"id":v["id"],"error":"config-invalid"});
                };
                // The main session wrote the change: its model is the builder.
                if let Some(model) = v["mainModel"].as_str() {
                    let Ok(model) = adlc_models::ModelId::parse(model) else {
                        return json!({"id":v["id"],"error":"config-invalid"});
                    };
                    config = config.with_builder(model);
                }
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
