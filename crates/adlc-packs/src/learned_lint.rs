//! Learned lint rules: the built-in advice rules that `learn propose` may turn into a team
//! lint rule (contract §9.2, "Finding fingerprints", and §7.1, "Propose learnings").
//!
//! A learned lint rule copies the matcher of one built-in advice rule into an `adlc-lint`
//! block with severity `error`. The matcher comes only from the pack data in the binary, never
//! from finding text. A floor rule is never a source, and the block holds no ignore, so a
//! learned rule only adds findings.

use crate::{PackError, manifest, rule_packs, team_lint};
use adlc_lint::{Doc, Linter};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The farthest an advice finding may be from a review finding, in lines, to name its check.
pub const MAX_LINE_DISTANCE: u64 = 3;

/// The rule keys that a learned rule may copy. Any other key keeps the source rule out.
const RULE_KEYS: &[&str] = &[
    "id", "severity", "message", "fix", "files", "exclude", "tests", "query", "nesting",
    "grammars", "requires", "unless", "scope",
];

/// One built-in advice rule that a learned rule may copy.
struct Source {
    /// The file globs of its language pack.
    files: Vec<String>,
    /// The grammar names of its language pack.
    grammars: Vec<String>,
    rule: Map<String, Value>,
}

/// The learnable sources by check: `<pack>-lint/<rule>`, the rule naming of `packs.off`.
fn sources() -> Result<&'static BTreeMap<String, Source>, PackError> {
    static SOURCES: OnceLock<Result<BTreeMap<String, Source>, PackError>> = OnceLock::new();
    SOURCES
        .get_or_init(|| {
            let floor = rule_packs::floor_rules()?;
            let mut out = BTreeMap::new();
            for pack in manifest::builtin()? {
                for check in &pack.static_checks {
                    let Some(file) = &check.lint else { continue };
                    let Some(bytes) = manifest::builtin_file(&pack.id, file) else {
                        continue;
                    };
                    let Ok(data) = serde_json::from_slice::<Value>(bytes) else {
                        continue;
                    };
                    for rule in data["rules"].as_array().into_iter().flatten() {
                        let Some(rule) = rule.as_object() else {
                            continue;
                        };
                        let Some(id) = rule.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let learnable = rule.get("severity") == Some(&json!("advice"))
                            && !floor.contains(id)
                            && rule.keys().all(|key| RULE_KEYS.contains(&key.as_str()));
                        if learnable {
                            out.insert(
                                format!("{}-lint/{id}", pack.id),
                                Source {
                                    files: pack.files.clone(),
                                    grammars: pack
                                        .grammars
                                        .iter()
                                        .map(|g| g.wasm.clone())
                                        .collect(),
                                    rule: rule.clone(),
                                },
                            );
                        }
                    }
                }
            }
            Ok(out)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Whether `check` names a built-in advice rule that a learned rule may copy. A floor rule,
/// an error rule, an unknown pack or an unknown rule is not learnable.
pub fn learnable(check: &str) -> bool {
    sources().is_ok_and(|sources| sources.contains_key(check))
}

/// The check of an advice finding of `rule` at `path`: `<pack>-lint/<rule>` of the built-in
/// language pack that owns the path, when that rule is learnable.
pub fn check_for(path: &str, rule: &str) -> Option<String> {
    let packs = manifest::builtin().ok()?;
    packs
        .iter()
        .filter(|pack| pack.owns(path))
        .map(|pack| format!("{}-lint/{rule}", pack.id))
        .find(|check| learnable(check))
}

/// One advice finding of a lint report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advice {
    pub rule: String,
    pub path: String,
    pub line: u64,
}

/// The check of a review finding at `path` and `line`: the learnable advice finding at the same
/// path within [`MAX_LINE_DISTANCE`] lines. The nearest line wins, then the lower check.
pub fn nearest_check(path: &str, line: u64, advice: &[Advice]) -> Option<String> {
    advice
        .iter()
        .filter(|item| item.path == path && item.line.abs_diff(line) <= MAX_LINE_DISTANCE)
        .filter_map(|item| Some((item.line.abs_diff(line), check_for(path, &item.rule)?)))
        .min()
        .map(|(_, check)| check)
}

/// The `adlc.lint/1` document of a learned rule with the id `id`: the matcher, message and fix
/// of the source rule of `check`, severity `error`, and the file globs and grammars of its
/// pack. `None` when `check` is not learnable.
pub fn block(check: &str, id: &str) -> Option<String> {
    let source = sources().ok()?.get(check)?;
    let mut rule = source.rule.clone();
    rule.insert("id".into(), json!(id));
    rule.insert("severity".into(), json!("error"));
    rule.entry("files").or_insert_with(|| json!(source.files));
    let structural = rule.contains_key("query") || rule.contains_key("nesting");
    if structural {
        rule.entry("grammars")
            .or_insert_with(|| json!(source.grammars));
    }
    let mut ordered = Map::new();
    for key in RULE_KEYS {
        if let Some(value) = rule.remove(*key) {
            ordered.insert((*key).into(), value);
        }
    }
    let doc = json!({"schema": "adlc.lint/1", "rules": [Value::Object(ordered)]});
    Some(format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).expect("lint JSON")
    ))
}

/// Whether a learned block loads as a team lint block of the `REVIEW.md` in `folder` (`.` for
/// the repository root), with every built-in grammar. The error names the reason.
pub fn loads(block: &str, folder: &str) -> Result<(), String> {
    let folder = if folder == "." {
        String::new()
    } else {
        format!("{folder}/")
    };
    let text = team_lint::scoped(block, &folder)?;
    let packs = manifest::builtin().map_err(|e| e.message.clone())?;
    let doc = Doc {
        source: format!("{}/learned", team_lint::PACK),
        text,
        files: vec![format!("{folder}**")],
        grammars: team_lint::grammars(packs).map_err(|e| e.message.clone())?,
    };
    Linter::load(vec![doc])
        .map(|_| ())
        .map_err(|error| error.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_advice_rules_of_language_packs_are_learnable() {
        assert!(learnable("rust-lint/dropped-error"));
        assert!(learnable("typescript-lint/dropped-error"));
        // An error rule already fails static checks.
        assert!(!learnable("rust-lint/sql-built-from-values"));
        // A common rule is a floor rule, even when it is advice.
        assert!(!learnable("common/secret-named-file-maybe"));
        assert!(!learnable("rust-lint/secret-named-file-maybe"));
        assert!(!learnable("rust-lint/no-such-rule"));
        assert_eq!(
            check_for("src/a.rs", "dropped-error").as_deref(),
            Some("rust-lint/dropped-error")
        );
        assert_eq!(check_for("src/a.py", "dropped-error"), None);
    }

    #[test]
    fn every_learnable_block_loads_and_is_an_error() {
        for check in sources().unwrap().keys() {
            let text = block(check, "learn-0123456789abcdef").unwrap();
            loads(&text, "src/api").unwrap_or_else(|why| panic!("{check}: {why}"));
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["rules"][0]["severity"], "error", "{check}");
            assert_eq!(value["rules"][0]["id"], "learn-0123456789abcdef", "{check}");
        }
    }
}
