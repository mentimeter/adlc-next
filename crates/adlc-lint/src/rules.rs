use crate::{
    ENGINE_IDS, Input, LintError, Severity,
    grammar::{Entry, Loaded},
    query, text,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tree_sitter::Query;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema: String,
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Rule {
    pub id: String,
    pub severity: Severity,
    pub message: String,
    pub fix: String,
    pub files: Option<Vec<String>>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub tests: Tests,
    #[serde(default)]
    pub listed: bool,
    pub query: Option<String>,
    pub pattern: Option<Patterns>,
    pub nesting: Option<Nesting>,
    pub file_name: Option<bool>,
    pub grammars: Option<Vec<String>>,
    #[serde(default)]
    pub requires: Vec<Relation>,
    #[serde(default)]
    pub unless: Vec<Relation>,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default)]
    pub multiline: bool,
    pub block: Option<String>,
    pub unless_line: Option<String>,
    pub unless_file: Option<String>,
    pub value: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tests {
    #[default]
    Include,
    Skip,
    Only,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Patterns {
    One(String),
    Many(Vec<String>),
}

impl Patterns {
    pub fn all(&self) -> &[String] {
        match self {
            Self::One(s) => std::slice::from_ref(s),
            Self::Many(v) => v,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Nesting {
    pub kinds: Vec<String>,
    pub limit: usize,
    #[serde(default)]
    pub not_under: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Value {
    pub capture: String,
    pub min_length: Option<usize>,
    pub min_entropy: Option<f64>,
    #[serde(default)]
    pub letter_and_digit: bool,
    pub not_match: Option<String>,
    pub unless_same: Option<UnlessSame>,
}

/// Drops a match whose value equals another group while a third group matches a regex.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnlessSame {
    pub capture: String,
    #[serde(rename = "where")]
    pub place: String,
    #[serde(rename = "match")]
    pub pattern: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Relation {
    pub relation: RelationKind,
    pub query: String,
    #[serde(default)]
    pub same: BTreeMap<String, String>,
    /// Exceptions for a context node. Each is checked from that node, one level deep.
    #[serde(default)]
    pub unless: Vec<Relation>,
}

impl Relation {
    /// This relation followed by its nested exceptions.
    pub fn with_nested(&self) -> impl Iterator<Item = &Relation> {
        std::iter::once(self).chain(&self.unless)
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RelationKind {
    InFile,
    Inside,
    Contains,
    Before,
}

pub(crate) struct LoadedRule {
    pub data: Rule,
    pub queries: Vec<Option<query::Compiled>>,
    pub text: text::Compiled,
}

impl Rule {
    pub fn error(&self, message: impl std::fmt::Display) -> LintError {
        LintError::new(format!("Rule `{}`: {message}", self.id))
    }

    pub fn applies(&self, input: &crate::Input) -> bool {
        self.files
            .as_ref()
            .is_none_or(|files| adlc_paths::glob::any_match(files, &input.path))
            && !adlc_paths::glob::any_match(&self.exclude, &input.path)
            && match self.tests {
                Tests::Include => true,
                Tests::Skip => !input.test,
                Tests::Only => input.test,
            }
    }

    pub fn needs_grammar(&self, input: &Input, name: &str) -> bool {
        self.applies(input)
            && (self.query.is_some() || self.nesting.is_some())
            && self
                .grammars
                .as_ref()
                .is_none_or(|names| names.iter().any(|n| n == name))
    }

    pub fn hit(&self, input: &crate::Input, start: usize, end: usize) -> crate::report::Hit {
        let (line, column) = crate::location(&input.bytes, start);
        let end_line = crate::location(&input.bytes, end.saturating_sub(1).max(start)).0;
        crate::report::Hit {
            finding: crate::Finding {
                rule: self.id.clone(),
                severity: self.severity,
                path: input.path.clone(),
                line,
                column,
                message: self.message.clone(),
                fix: self.fix.clone(),
            },
            end_line,
            listed: self.listed,
        }
    }
}

pub(crate) fn globs(files: &[String]) -> Result<(), LintError> {
    let config = serde_json::json!({"harnessOwned":files}).to_string();
    adlc_paths::config::harness_owned(Some(&config)).map_err(|e| LintError::new(e.to_string()))?;
    Ok(())
}

pub(crate) fn compile_query(
    rule: &Rule,
    source: &str,
    grammar: &Loaded,
    capture: &str,
) -> Result<Arc<Query>, LintError> {
    if !text_predicates_only(source) {
        return Err(rule.error("only the ten text predicates are allowed."));
    }
    let query = grammar
        .query(source)
        .map_err(|e| rule.error(format!("query does not compile on {}: {e}", grammar.name)))?;
    if query.capture_index_for_name(capture).is_none() {
        return Err(rule.error(format!("query needs @{capture}.")));
    }
    for i in 0..query.pattern_count() {
        if !query.general_predicates(i).is_empty()
            || !query.property_settings(i).is_empty()
            || !query.property_predicates(i).is_empty()
        {
            return Err(rule.error("only text predicates are allowed."));
        }
    }
    Ok(query)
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
                    "any-eq?",
                    "any-not-eq?",
                    "match?",
                    "not-match?",
                    "any-match?",
                    "any-not-match?",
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

/// # Panics
/// Panics if a grammar selected for eager checking is not loaded.
pub(crate) fn load(
    source: &str,
    grammars: &[Entry],
    selective: bool,
) -> Result<Vec<LoadedRule>, LintError> {
    let value: serde_json::Value = serde_json::from_str(source)
        .map_err(|e| LintError::new(format!("Invalid rule data: {e}")))?;
    if let Some(rules) = value["rules"].as_array() {
        for rule in rules {
            let data = serde_json::from_value::<Rule>(rule.clone())
                .map_err(|e| LintError::new(format!("Rule {}: {e}", rule["id"])))?;
            let before = data
                .requires
                .iter()
                .chain(&data.unless)
                .flat_map(Relation::with_nested)
                .any(|r| matches!(r.relation, RelationKind::Before));
            for (field, allowed) in [
                ("multiline", data.pattern.is_some()),
                ("block", data.pattern.is_some()),
                ("unlessLine", data.pattern.is_some()),
                (
                    "unlessFile",
                    data.pattern.is_some() || data.file_name == Some(true),
                ),
                ("grammars", data.query.is_some() || data.nesting.is_some()),
                ("scope", before),
            ] {
                if rule.get(field).is_some() && !allowed {
                    return Err(data.error(format!(
                        "{field} does not apply to this matcher or its relations."
                    )));
                }
            }
        }
    }
    let doc: Document = serde_json::from_value(value).map_err(|e| LintError::new(e.to_string()))?;
    if doc.schema != "adlc.lint/1" {
        return Err(LintError::new("Expected adlc.lint/1."));
    }
    let mut ids = BTreeSet::new();
    doc.rules
        .into_iter()
        .map(|rule| {
            if rule.id.is_empty()
                || !rule
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                || ENGINE_IDS.contains(&rule.id.as_str())
                || !ids.insert(rule.id.clone())
            {
                return Err(rule.error("id must be a unique lowercase slug, not an engine id."));
            }
            if rule.message.trim().is_empty() || rule.fix.trim().is_empty() {
                return Err(rule.error("message and fix must not be empty."));
            }
            if rule.file_name == Some(false)
                || [
                    rule.query.is_some(),
                    rule.pattern.is_some(),
                    rule.nesting.is_some(),
                    rule.file_name.is_some(),
                ]
                .into_iter()
                .filter(|v| *v)
                .count()
                    != 1
            {
                return Err(rule.error("choose exactly one matcher."));
            }
            for files in [rule.files.as_deref().unwrap_or_default(), &rule.exclude] {
                globs(files).map_err(|e| rule.error(e.message))?;
            }
            let structural = rule.query.is_some() || rule.nesting.is_some();
            if structural && grammars.is_empty() {
                return Err(rule.error("supply grammars for structural rules."));
            }
            if let Some(names) = &rule.grammars
                && (names.is_empty()
                    || names
                        .iter()
                        .any(|name| !grammars.iter().any(|g| &g.name == name)))
            {
                return Err(rule.error("unknown or empty grammar selection."));
            }
            if rule
                .requires
                .iter()
                .chain(&rule.unless)
                .flat_map(Relation::with_nested)
                .any(|r| matches!(r.relation, RelationKind::Before))
                && rule.scope.is_empty()
            {
                return Err(rule.error("before needs scope node kinds."));
            }
            if rule
                .requires
                .iter()
                .chain(&rule.unless)
                .flat_map(|r| &r.unless)
                .any(|r| !r.unless.is_empty())
            {
                return Err(rule.error("nest a relation's unless one level only."));
            }
            if rule.query.is_none() && (!rule.requires.is_empty() || !rule.unless.is_empty()) {
                return Err(rule.error("relations need a query matcher."));
            }
            if selective {
                if rule
                    .nesting
                    .as_ref()
                    .is_some_and(|n| n.kinds.is_empty() || n.limit == 0)
                {
                    return Err(rule.error("nesting needs kinds and a positive limit."));
                }
                for source in rule
                    .query
                    .iter()
                    .chain(
                        rule.requires
                            .iter()
                            .chain(&rule.unless)
                            .flat_map(Relation::with_nested)
                            .map(|r| &r.query),
                    )
                {
                    if !text_predicates_only(source) {
                        return Err(rule.error("only the ten text predicates are allowed."));
                    }
                }
            }
            let mut queries = Vec::new();
            for entry in grammars {
                if selective || rule
                    .grammars
                    .as_ref()
                    .is_some_and(|names| !names.contains(&entry.name))
                {
                    queries.push(None);
                    continue;
                }
                let grammar = entry.loaded.as_ref().expect(
                    "Internal lint error: eager grammar is missing. Report this failure and repeat loading."
                );
                queries.push(compile(&rule, grammar)?);
            }
            let text = text::Compiled::new(&rule)?;
            Ok(LoadedRule {
                data: rule,
                queries,
                text,
            })
        })
        .collect()
}

fn compile(rule: &Rule, grammar: &Loaded) -> Result<Option<query::Compiled>, LintError> {
    let mut kinds: Vec<_> = rule.scope.iter().collect();
    if let Some(nesting) = &rule.nesting {
        if nesting.kinds.is_empty() || nesting.limit == 0 {
            return Err(rule.error("nesting needs kinds and a positive limit."));
        }
        kinds.extend(nesting.kinds.iter().chain(&nesting.not_under));
    }
    for kind in kinds {
        if grammar.language.id_for_node_kind(kind, true) == 0 {
            return Err(rule.error(format!("unknown node kind `{kind}` in {}.", grammar.name)));
        }
    }
    rule.query
        .as_ref()
        .map(|_| query::Compiled::new(rule, grammar))
        .transpose()
}

/// # Panics
/// Panics if the selection references an invalid rule/grammar or an unloaded grammar,
/// or a compiler worker cannot start or panics.
pub(crate) fn compile_selected(
    rules: &mut [LoadedRule],
    grammars: &[Entry],
    pairs: &[(usize, usize)],
) -> Result<(), LintError> {
    let mut jobs = Vec::new();
    for &(rule_index, grammar_index) in pairs {
        jobs.push((
            rule_index,
            grammar_index,
            &rules[rule_index].data,
            grammars[grammar_index].loaded.as_ref().expect(
                "Internal lint error: selected grammar is missing. Report this failure and repeat loading."
            ),
        ));
    }
    if jobs.is_empty() {
        return Ok(());
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4)
        .min(jobs.len());
    let next = AtomicUsize::new(0);
    let compiled = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let jobs = &jobs;
                let next = &next;
                scope.spawn(adlc_base::clock::carried(move || {
                    let mut results = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(ri, gi, rule, grammar)) = jobs.get(index) else {
                            break;
                        };
                        results.push((index, compile(rule, grammar).map(|query| (ri, gi, query))));
                    }
                    results
                }))
            })
            .collect();
        let mut results: Vec<_> = handles
            .into_iter()
            .flat_map(|handle| {
                handle.join().expect(
                    "Lint query compiler panicked. Report this failure and repeat the request.",
                )
            })
            .collect();
        // Jobs are indexed in document order. Sort before inspecting errors so
        // scheduling cannot change which failure is returned.
        results.sort_unstable_by_key(|(index, _)| *index);
        results
            .into_iter()
            .map(|(_, result)| result)
            .collect::<Result<Vec<_>, _>>()
    })?;
    for (rule, grammar, query) in compiled {
        rules[rule].queries[grammar] = query;
    }
    Ok(())
}
