//! Team lint rules: `adlc-lint` blocks in the base `REVIEW.md` files and their
//! imports (contract §11.3, "Team lint rules").
//!
//! Each block is one `adlc.lint/1` document. The core loads each block alone. A
//! block that does not load stays prose for the reviewers and gets a notice; the
//! other blocks still run. Team rules only add findings: a block cannot hold an
//! ignore, and it never changes a pack rule or a review finding.

use crate::{
    PackError,
    manifest::{self, Pack},
    team_rules::{self, TeamRules},
};
pub use adlc_lint::Doc;
use adlc_lint::{Grammar, Input, Linter};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// The info string of a team lint block.
pub const BLOCK: &str = "adlc-lint";
/// The prefix of every team rule id.
pub const RULE_PREFIX: &str = "team-";
/// The pack name that statements and notices use for team rules.
pub const PACK: &str = "team";

/// The team lint documents that load, and a notice for each block that does not.
#[derive(Default)]
pub struct TeamLint {
    pub docs: Vec<Doc>,
    pub notices: Vec<String>,
}

/// The fenced blocks with info string `info` in `text`, in order.
pub fn fenced(text: &str, info: &str) -> Vec<String> {
    let mut found = vec![];
    // The open fence, whether it is a wanted block, and its body.
    let mut open: Option<(&str, bool, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((fence, wanted, body)) = open.as_mut() {
            if trimmed == *fence {
                if *wanted {
                    found.push(std::mem::take(body));
                }
                open = None;
            } else if *wanted {
                body.push_str(line);
                body.push('\n');
            }
            continue;
        }
        for fence in ["```", "~~~"] {
            if let Some(rest) = trimmed.strip_prefix(fence) {
                open = Some((fence, rest.trim() == info, String::new()));
                break;
            }
        }
    }
    found
}

/// Whether `.adlc/config.json` text keeps team lint rules on. They are on by
/// default; `review.lintRules: false` turns them off.
pub fn enabled(config: Option<&str>) -> bool {
    let Some(text) = config else {
        return true;
    };
    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    value["review"]["lintRules"].as_bool() != Some(false)
}

/// Read team lint rules for `paths` from the run base, with the base config.
pub fn for_paths(top: &Path, base: &str, paths: &[String]) -> Result<TeamLint, PackError> {
    let fail = |message: String| {
        PackError::new(
            message,
            "Check that the run base commit is in the repository, then call done again.",
        )
    };
    let config = team_rules::base_text(top, base, ".adlc/config.json").map_err(fail)?;
    if !enabled(config.as_deref()) {
        return Ok(TeamLint::default());
    }
    let rules = team_rules::read(top, base, &team_rules::governing(paths)).map_err(fail)?;
    if !rules
        .guides
        .values()
        .any(|text| !fenced(text, BLOCK).is_empty())
    {
        return Ok(TeamLint::default());
    }
    let packs = manifest::builtin()?;
    let inputs: Vec<Input> = paths
        .iter()
        .map(|path| Input {
            renamed_from: None,
            path: path.clone(),
            bytes: vec![],
            changed: None,
            test: packs.iter().any(|p| p.is_test(path)),
        })
        .collect();
    docs(&rules, &grammars(packs)?, &inputs)
}

/// Every built-in grammar once, so team rules can use queries in any language.
pub(crate) fn grammars(packs: &[Pack]) -> Result<Vec<Grammar>, PackError> {
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for pack in packs {
        for grammar in &pack.grammars {
            if !seen.insert(grammar.wasm.clone()) {
                continue;
            }
            let bytes = manifest::builtin_file(&pack.id, &grammar.wasm).ok_or_else(|| {
                PackError::new(
                    format!("Pack `{}` has no embedded `{}`.", pack.id, grammar.wasm),
                    "Restore the built-in pack assets or reinstall the core, then repeat the request.",
                )
            })?;
            out.push(Grammar {
                name: grammar.wasm.clone(),
                files: grammar.files.clone(),
                bytes: bytes.to_vec(),
            });
        }
    }
    Ok(out)
}

/// Build one document for each `adlc-lint` block in `rules`. A block that does
/// not parse or load for `inputs` gets a notice instead.
pub fn docs(
    rules: &TeamRules,
    grammars: &[Grammar],
    inputs: &[Input],
) -> Result<TeamLint, PackError> {
    let mut out = TeamLint::default();
    for (path, text) in &rules.guides {
        let root = rules.governed_by.get(path).unwrap_or(path);
        let folder = root.strip_suffix(team_rules::RULE_FILE).unwrap_or_default();
        for (index, block) in fenced(text, BLOCK).iter().enumerate() {
            let label = format!("{BLOCK} block {} in {path}", index + 1);
            let doc = match scoped(block, folder) {
                Ok(text) => Doc {
                    source: format!("{PACK}/{path}#{}", index + 1),
                    text,
                    files: vec![format!("{folder}**")],
                    grammars: grammars.to_vec(),
                },
                Err(why) => {
                    out.notices
                        .push(format!("Kept the {label} as prose: {why}."));
                    continue;
                }
            };
            match Linter::load_for(vec![doc.clone()], inputs) {
                Ok(_) => out.docs.push(doc),
                Err(error) => out
                    .notices
                    .push(format!("Kept the {label} as prose: {}", error.message)),
            }
        }
    }
    Ok(out)
}

/// Prefix rule ids with [`RULE_PREFIX`] and scope rule globs to `folder`.
pub(crate) fn scoped(block: &str, folder: &str) -> Result<String, String> {
    let mut value: Value =
        serde_json::from_str(block).map_err(|_| "it is not valid JSON".to_string())?;
    let rules = value["rules"]
        .as_array_mut()
        .ok_or_else(|| "it needs a `rules` list".to_string())?;
    for rule in rules {
        let id = rule["id"]
            .as_str()
            .ok_or_else(|| "each rule needs an `id`".to_string())?;
        rule["id"] = Value::String(format!("{RULE_PREFIX}{id}"));
        for key in ["files", "exclude"] {
            let Some(globs) = rule.get_mut(key).and_then(Value::as_array_mut) else {
                continue;
            };
            for glob in globs {
                let text = glob
                    .as_str()
                    .ok_or_else(|| format!("`{key}` holds a non-string glob"))?;
                if text.starts_with('/') || text.split('/').any(|p| p == ".." || p == ".") {
                    return Err(format!(
                        "the glob `{text}` must be relative to the folder of its REVIEW.md"
                    ));
                }
                *glob = Value::String(format!("{folder}{text}"));
            }
        }
    }
    Ok(value.to_string())
}

/// The `pack:team` record of a closing statement (contract 9.2, "Rule pack
/// evidence"), or `None` when no base `REVIEW.md` or import holds a team lint
/// block. Its digest covers each block with its source. `source` is
/// `team-rules`, or `off` when the base config turns team lint rules off.
pub fn evidence(top: &Path, base: &str) -> Result<Option<Value>, PackError> {
    use sha2::{Digest, Sha256};
    let fail = |message: String| {
        PackError::new(
            message,
            "Check that the run base commit is in the repository, then call done again.",
        )
    };
    let config = team_rules::base_text(top, base, ".adlc/config.json").map_err(fail)?;
    let rules =
        team_rules::read(top, base, &team_rules::every(top, base).map_err(fail)?).map_err(fail)?;
    let mut hasher = Sha256::new();
    let mut count = 0;
    for (path, text) in &rules.guides {
        for (index, block) in fenced(text, BLOCK).iter().enumerate() {
            count += 1;
            hasher.update(format!("{path}#{}\0{block}\0", index + 1).as_bytes());
        }
    }
    if count == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::json!({
        "schema": "adlc.rule-pack/1",
        "pack": PACK,
        "digest": format!("sha256:{}", adlc_evidence::lower_hex(&hasher.finalize())),
        "source": if enabled(config.as_deref()) { "team-rules" } else { "off" },
    })))
}

/// The info string of a block of examples for team lint rules.
pub const EXAMPLES_BLOCK: &str = "adlc-lint-examples";

/// Must-match and must-not-match texts for one team lint rule.
struct Examples {
    path: String,
    must_match: Vec<String>,
    must_not_match: Vec<String>,
}

/// Parse `{"<rule id>": {"path": …, "match": […], "noMatch": […]}}`, refusing
/// unknown keys and wrong types.
fn parse_examples(block: &str) -> Option<Vec<(String, Examples)>> {
    let value: Value = serde_json::from_str(block).ok()?;
    let texts = |value: Option<&Value>| -> Option<Vec<String>> {
        match value {
            None => Some(vec![]),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().map(String::from))
                .collect(),
            Some(_) => None,
        }
    };
    value
        .as_object()?
        .iter()
        .map(|(id, cases)| {
            let cases = cases.as_object()?;
            if cases
                .keys()
                .any(|key| !["path", "match", "noMatch"].contains(&key.as_str()))
            {
                return None;
            }
            Some((
                id.clone(),
                Examples {
                    path: cases.get("path")?.as_str()?.to_string(),
                    must_match: texts(cases.get("match"))?,
                    must_not_match: texts(cases.get("noMatch"))?,
                },
            ))
        })
        .collect()
}

/// Run the `adlc-lint-examples` blocks of `examples` against the team lint rules
/// of `rules`, with no model. Returns one line for each example that fails, and
/// for each example block that cannot be read. A rule id in an example block is
/// the id without the `team-` prefix.
pub fn check_examples(rules: &TeamRules, examples: &TeamRules) -> Result<Vec<String>, PackError> {
    let grammars = grammars(manifest::builtin()?)?;
    let mut failures = vec![];
    for (source, text) in &examples.guides {
        for block in fenced(text, EXAMPLES_BLOCK) {
            let parsed = match parse_examples(&block) {
                Some(parsed) => parsed,
                None => {
                    failures.push(format!(
                        "The {EXAMPLES_BLOCK} block in {source} is not a valid example object."
                    ));
                    continue;
                }
            };
            for (id, cases) in parsed {
                let rule = format!("{RULE_PREFIX}{id}");
                let all = cases
                    .must_match
                    .iter()
                    .map(|t| (t, true))
                    .chain(cases.must_not_match.iter().map(|t| (t, false)));
                for (case, wanted) in all {
                    let lines = case.lines().count().max(1);
                    let input = Input {
                        renamed_from: None,
                        path: cases.path.clone(),
                        bytes: case.as_bytes().to_vec(),
                        changed: Some((1..=lines).collect()),
                        test: false,
                    };
                    let team = docs(rules, &grammars, std::slice::from_ref(&input))?;
                    let found = match Linter::load_for(team.docs, std::slice::from_ref(&input)) {
                        Ok(mut linter) => {
                            let known = linter.ids();
                            linter
                                .lint(
                                    std::slice::from_ref(&input),
                                    &known,
                                    &adlc_lint::Limits::default(),
                                )
                                .findings
                                .iter()
                                .any(|f| f.rule == rule)
                        }
                        Err(_) => false,
                    };
                    if found != wanted {
                        failures.push(format!(
                            "{rule} {} `{}` in {}, as {source} expects it to.",
                            if wanted { "does not flag" } else { "flags" },
                            case.lines().next().unwrap_or_default(),
                            cases.path
                        ));
                    }
                }
            }
        }
    }
    Ok(failures)
}
