use crate::{
    MutatorError,
    grammar::Loaded,
    substitute::{Compiled, Substitute},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use tree_sitter::Query;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema: String,
    rules: Vec<Rule>,
    /// A query whose `@code` captures are executable code. Without it, every
    /// token outside a grammar extra counts as code.
    code: Option<String>,
    /// Named templates that put one mutant behind a switch. A rule names one in `switch`.
    switch: Option<std::collections::BTreeMap<String, String>>,
    /// How the core picks the mutants it runs from all generated mutants. Without it, it runs all.
    select: Option<SelectDoc>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SelectDoc {
    #[serde(default)]
    drop: Vec<String>,
    twins: Option<TwinsDoc>,
    #[serde(default)]
    per_line: bool,
    cap: Option<usize>,
    #[serde(default)]
    shadow: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TwinsDoc {
    rule: String,
    #[serde(default)]
    same: Vec<String>,
    #[serde(default)]
    inside: Vec<String>,
    #[serde(default)]
    split: Vec<String>,
}
/// The loaded `select` of the rules file. See `Mutator::select`.
pub(crate) struct Selection {
    /// The tier of each rule. A lower tier ranks first.
    pub tiers: BTreeMap<String, u32>,
    pub drop: BTreeSet<String>,
    pub twins: Option<Twins>,
    pub per_line: bool,
    pub cap: Option<usize>,
    /// Keep every mutant and only mark the ones that the steps would keep.
    pub shadow: bool,
}
/// A mutant of `rule` is dropped when a kept twin exists on its line.
pub(crate) struct Twins {
    pub rule: String,
    /// Twin rules whose mutant has the same column and original text.
    pub same: BTreeSet<String>,
    /// Twin rules whose mutant lies at bracket depth 0 inside the original text.
    pub inside: BTreeSet<String>,
    /// Tokens that, at bracket depth 0 in the original text, stop an `inside` twin.
    pub split: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    name: String,
    query: String,
    replacement: Option<String>,
    substitute: Option<Substitute>,
    grammars: Option<Vec<String>>,
    /// The name of the switch template. The query then also captures `@wrap`.
    switch: Option<String>,
    /// The rank of the rule's mutants in selection. A lower tier ranks first.
    tier: Option<u32>,
}
pub(crate) struct LoadedRule {
    pub name: String,
    pub replacement: Option<String>,
    pub substitute: Option<Compiled>,
    pub queries: Vec<Option<Arc<Query>>>,
    /// The parsed switch template, when the rule has one.
    pub switch: Option<Template>,
}
/// One part of a switch template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Text(String),
    Number,
    Name,
    Dir,
    Mutated,
    Original,
}
/// A switch template: text around the mutated and the original code of one mutant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Template(pub Vec<Part>);
const PLACEHOLDERS: [(&str, Part); 5] = [
    ("{id}", Part::Number),
    ("{name}", Part::Name),
    ("{dir}", Part::Dir),
    ("{mutated}", Part::Mutated),
    ("{original}", Part::Original),
];
impl Template {
    /// Splits the text at its placeholders. A template is one line, and holds `{mutated}`
    /// and `{original}` once each, so a switched file keeps one copy of each.
    fn parse(text: &str) -> Option<Self> {
        if text.contains(['\r', '\n']) {
            return None;
        }
        let mut parts = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let next = PLACEHOLDERS
                .iter()
                .filter_map(|(word, part)| Some((rest.find(word)?, *word, part)))
                .min_by_key(|(at, _, _)| *at);
            let Some((at, word, part)) = next else {
                parts.push(Part::Text(rest.to_owned()));
                break;
            };
            if at > 0 {
                parts.push(Part::Text(rest[..at].to_owned()));
            }
            parts.push(part.clone());
            rest = &rest[at + word.len()..];
        }
        let once = |wanted: &Part| parts.iter().filter(|part| *part == wanted).count() == 1;
        (once(&Part::Mutated) && once(&Part::Original) && parts.contains(&Part::Number))
            .then_some(Self(parts))
    }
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
    pub code: Vec<Option<Arc<Query>>>,
    pub select: Option<Selection>,
}
fn code_queries(text: &str, grammars: &[Loaded]) -> Result<Vec<Option<Arc<Query>>>, MutatorError> {
    let error = |message: String| MutatorError::new(format!("The code query: {message}"));
    if !text_predicates_only(text) {
        return Err(error(
            "only the declared text predicates are allowed.".into(),
        ));
    }
    grammars
        .iter()
        .map(|grammar| {
            let query = grammar.grammar.query(text).map_err(|e| {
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
    let mut templates = std::collections::BTreeMap::new();
    for (name, text) in document.switch.unwrap_or_default() {
        let template = Template::parse(&text).ok_or_else(|| {
            MutatorError::new(format!(
                "Switch template `{name}`: write one line with {{id}}, and with {{mutated}} and {{original}} once each."
            ))
        })?;
        templates.insert(name, template);
    }
    let mut names = BTreeSet::new();
    let mut tiers = BTreeMap::new();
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
            let query = grammar.grammar.query(&rule.query).map_err(|e| {
                error(format!(
                    "query does not compile on {}: {e}",
                    grammar.grammar.name
                ))
            })?;
            if query.capture_index_for_name("target").is_none() {
                return Err(error("query needs @target.".into()));
            }
            if rule.switch.is_some() && query.capture_index_for_name("wrap").is_none() {
                return Err(error("a rule with switch needs @wrap in its query.".into()));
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
        let switch = rule
            .switch
            .as_ref()
            .map(|name| {
                templates
                    .get(name)
                    .cloned()
                    .ok_or_else(|| error(format!("unknown switch template `{name}`.")))
            })
            .transpose()?;
        if let Some(tier) = rule.tier {
            tiers.insert(rule.name.clone(), tier);
        }
        out.push(LoadedRule {
            name: rule.name,
            replacement: rule.replacement,
            substitute,
            queries,
            switch,
        });
    }
    let select = document
        .select
        .map(|select| selection(select, &names, tiers))
        .transpose()?;
    Ok(LoadedRules {
        rules: out,
        code,
        select,
    })
}
fn selection(
    select: SelectDoc,
    names: &BTreeSet<String>,
    tiers: BTreeMap<String, u32>,
) -> Result<Selection, MutatorError> {
    let error = |message: String| MutatorError::new(format!("The select of the rules: {message}"));
    if let Some(missing) = names.iter().find(|name| !tiers.contains_key(*name)) {
        return Err(error(format!(
            "rule `{missing}` has no tier. Give every rule a tier, so selection can rank it."
        )));
    }
    let known = |list: &[String], field: &str| -> Result<BTreeSet<String>, MutatorError> {
        match list.iter().find(|name| !names.contains(*name)) {
            Some(name) => Err(error(format!("{field} names unknown rule `{name}`."))),
            None => Ok(list.iter().cloned().collect()),
        }
    };
    let drop = known(&select.drop, "drop")?;
    let twins = select
        .twins
        .map(|twins| {
            known(std::slice::from_ref(&twins.rule), "twins.rule")?;
            if twins.split.iter().any(String::is_empty) {
                return Err(error("twins.split holds an empty token.".into()));
            }
            Ok(Twins {
                same: known(&twins.same, "twins.same")?,
                inside: known(&twins.inside, "twins.inside")?,
                rule: twins.rule,
                split: twins.split,
            })
        })
        .transpose()?;
    if select.cap == Some(0) {
        return Err(error("cap must be 1 or more, or absent.".into()));
    }
    Ok(Selection {
        tiers,
        drop,
        twins,
        per_line: select.per_line,
        cap: select.cap,
        shadow: select.shadow,
    })
}
