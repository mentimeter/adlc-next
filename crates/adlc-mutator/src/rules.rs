use crate::{
    MutatorError,
    grammar::Loaded,
    substitute::{Compiled, Substitute},
};
use serde::Deserialize;
use std::collections::BTreeSet;
use tree_sitter::Query;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema: String,
    rules: Vec<Rule>,
    /// A query whose `@code` captures are executable code. Without it, every
    /// token outside a grammar extra counts as code.
    code: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    name: String,
    query: String,
    replacement: Option<String>,
    substitute: Option<Substitute>,
    grammars: Option<Vec<String>>,
}
pub(crate) struct LoadedRule {
    pub name: String,
    pub replacement: Option<String>,
    pub substitute: Option<Compiled>,
    pub queries: Vec<Option<Query>>,
}
fn text_predicates_only(source: &str) -> bool {
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if c == '"' {
                        break;
                    }
                }
            }
            ';' => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '#' => {
                let mut name = String::new();
                while let Some(c) = chars.peek().copied() {
                    if !c.is_ascii_alphanumeric() && !['-', '_', '?', '!'].contains(&c) {
                        break;
                    }
                    name.push(c);
                    chars.next();
                }
                if ![
                    "eq?",
                    "not-eq?",
                    "match?",
                    "not-match?",
                    "any-of?",
                    "not-any-of?",
                ]
                .contains(&name.as_str())
                {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}
/// The rules and, per grammar, the compiled `code` query.
pub(crate) struct LoadedRules {
    pub rules: Vec<LoadedRule>,
    pub code: Vec<Option<Query>>,
}
fn code_queries(text: &str, grammars: &[Loaded]) -> Result<Vec<Option<Query>>, MutatorError> {
    let error = |message: String| MutatorError::new(format!("The code query: {message}"));
    if !text_predicates_only(text) {
        return Err(error(
            "only the declared text predicates are allowed.".into(),
        ));
    }
    grammars
        .iter()
        .map(|grammar| {
            let query = Query::new(&grammar.grammar.language, text).map_err(|e| {
                error(format!(
                    "it does not compile on {}: {e}",
                    grammar.grammar.name
                ))
            })?;
            if query.capture_index_for_name("code").is_none() {
                return Err(error("it needs @code.".into()));
            }
            for index in 0..query.pattern_count() {
                if !query.general_predicates(index).is_empty()
                    || !query.property_settings(index).is_empty()
                    || !query.property_predicates(index).is_empty()
                {
                    return Err(error("only text predicates are allowed.".into()));
                }
            }
            Ok(Some(query))
        })
        .collect()
}
pub(crate) fn load(text: &str, grammars: &[Loaded]) -> Result<LoadedRules, MutatorError> {
    // Preserve the name even when deserialization rejects an unknown field.
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| MutatorError::new(format!("Invalid rule data: {e}")))?;
    if let Some(rules) = value["rules"].as_array() {
        for rule in rules {
            serde_json::from_value::<Rule>(rule.clone())
                .map_err(|e| MutatorError::new(format!("Rule {}: {e}", rule["name"])))?;
        }
    }
    let document: Document = serde_json::from_value(value)
        .map_err(|e| MutatorError::new(format!("Invalid rule data: {e}")))?;
    if document.schema != "adlc.rules/1" {
        return Err(MutatorError::new("Expected adlc.rules/1."));
    }
    let code = match &document.code {
        Some(text) => code_queries(text, grammars)?,
        None => grammars.iter().map(|_| None).collect(),
    };
    let mut names = BTreeSet::new();
    let mut out = Vec::new();
    for rule in document.rules {
        let error = |message: String| MutatorError::new(format!("Rule `{}`: {message}", rule.name));
        if !text_predicates_only(&rule.query) {
            return Err(error(
                "only the declared text predicates are allowed.".into(),
            ));
        }
        if rule.name.is_empty()
            || !rule
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !names.insert(rule.name.clone())
        {
            return Err(error("name must be a unique lowercase slug.".into()));
        }
        if rule.replacement.is_some() == rule.substitute.is_some() {
            return Err(error(
                "choose exactly one of replacement and substitute.".into(),
            ));
        }
        if let Some(scope) = &rule.grammars {
            for name in scope {
                if !grammars.iter().any(|g| &g.grammar.name == name) {
                    return Err(error(format!("unknown grammar `{name}`.")));
                }
            }
        }
        let substitute = rule
            .substitute
            .as_ref()
            .map(Compiled::new)
            .transpose()
            .map_err(|e| error(e.message))?;
        let mut queries = Vec::new();
        for grammar in grammars {
            if rule
                .grammars
                .as_ref()
                .is_some_and(|scope| !scope.contains(&grammar.grammar.name))
            {
                queries.push(None);
                continue;
            }
            let query = Query::new(&grammar.grammar.language, &rule.query).map_err(|e| {
                error(format!(
                    "query does not compile on {}: {e}",
                    grammar.grammar.name
                ))
            })?;
            if query.capture_index_for_name("target").is_none() {
                return Err(error("query needs @target.".into()));
            }
            for index in 0..query.pattern_count() {
                if !query.general_predicates(index).is_empty()
                    || !query.property_settings(index).is_empty()
                    || !query.property_predicates(index).is_empty()
                {
                    return Err(error("only text predicates are allowed.".into()));
                }
            }
            queries.push(Some(query));
        }
        out.push(LoadedRule {
            name: rule.name,
            replacement: rule.replacement,
            substitute,
            queries,
        });
    }
    Ok(LoadedRules { rules: out, code })
}
