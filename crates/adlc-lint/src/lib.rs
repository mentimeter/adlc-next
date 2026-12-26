//! Data-only lint rules over sandboxed syntax trees and raw text.
mod config;
mod grammar;
mod ignores;
mod query;
mod reason;
mod report;
mod rules;
mod text;

pub use config::{PathIgnore, path_ignores, too_broad};
pub use report::{Finding, Ignore, Listed, ListedFinding, Report, Severity, Skipped};
use std::{
    collections::BTreeSet,
    fmt,
    time::{Duration, Instant},
};

pub const COMMON_RULES: &str = include_str!("../rules/common.json");
/// Whether a reason passes the reason rule of ignore comments (§11.3).
pub fn reason_valid(reason: &str) -> bool {
    reason::valid(reason)
}

pub const ENGINE_IDS: &[&str] = &["ignore-needs-reason", "ignore-unused", "lint-incomplete"];

#[derive(Clone)]
pub struct Grammar {
    pub name: String,
    pub files: Vec<String>,
    pub bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct Doc {
    pub source: String,
    pub text: String,
    pub files: Vec<String>,
    pub grammars: Vec<Grammar>,
}

#[derive(Clone)]
pub struct Input {
    /// A pure rename's source path and that source's test-file flag.
    pub renamed_from: Option<(String, bool)>,
    pub path: String,
    pub bytes: Vec<u8>,
    /// One-based changed lines. `None` means every line.
    pub changed: Option<BTreeSet<usize>>,
    pub test: bool,
}

pub struct Limits {
    pub parse: Duration,
    pub query: Duration,
    pub text_bytes: usize,
    pub deadline: Option<Instant>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            parse: Duration::from_secs(5),
            query: Duration::from_secs(5),
            text_bytes: 4 * 1024 * 1024,
            deadline: None,
        }
    }
}

#[derive(Debug)]
pub struct LintError {
    pub message: String,
    pub next: String,
}

impl LintError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: "Fix the rule data against adlc.lint/1, then repeat the request.".into(),
        }
    }
}

impl fmt::Display for LintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}
impl std::error::Error for LintError {}

struct LoadedDoc {
    files: Vec<String>,
    grammars: Vec<grammar::Entry>,
    rules: Vec<rules::LoadedRule>,
}

pub struct Linter {
    docs: Vec<LoadedDoc>,
    prepared: Option<BTreeSet<(String, bool)>>,
}

/// Prepared grammar coordinates and structural (document, rule, grammar) coordinates.
/// Text matchers are always prepared and do not depend on input selection.
/// Coordinates are relative to the same document list.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct SelectionPlan {
    grammars: BTreeSet<(usize, usize)>,
    rules: BTreeSet<(usize, usize, usize)>,
}

impl SelectionPlan {
    fn select_doc(
        &mut self,
        document: usize,
        files: &[String],
        grammars: &[grammar::Entry],
        rules: &[rules::LoadedRule],
        inputs: &[Input],
    ) {
        for input in inputs {
            if !adlc_paths::glob::any_match(files, &input.path) {
                continue;
            }
            let Some(index) = grammars
                .iter()
                .position(|g| adlc_paths::glob::any_match(&g.files, &input.path))
            else {
                continue;
            };
            for (rule_index, rule) in rules.iter().enumerate() {
                if rule.data.needs_grammar(input, &grammars[index].name) {
                    self.grammars.insert((document, index));
                    self.rules.insert((document, rule_index, index));
                }
            }
        }
    }
}

/// Validate grammar-independent data once, then cheaply plan different inputs.
/// Does not read grammar bytes or compile tree-sitter queries.
#[doc(hidden)]
pub struct SelectionPlanner {
    docs: Vec<LoadedDoc>,
}

impl SelectionPlanner {
    pub fn new(docs: &[Doc]) -> Result<Self, LintError> {
        let docs = docs
            .iter()
            .map(|doc| {
                let load = || {
                    let grammars = grammar_entries(doc)?;
                    let rules = rules::load(&doc.text, &grammars, true)?;
                    Ok(LoadedDoc {
                        files: doc.files.clone(),
                        grammars,
                        rules,
                    })
                };
                load().map_err(|mut e: LintError| {
                    e.message = format!("{}: {}", doc.source, e.message);
                    e
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { docs })
    }

    pub fn plan(&self, inputs: &[Input]) -> SelectionPlan {
        let mut plan = SelectionPlan::default();
        for (index, doc) in self.docs.iter().enumerate() {
            plan.select_doc(index, &doc.files, &doc.grammars, &doc.rules, inputs);
        }
        plan
    }
}

fn grammar_entries(doc: &Doc) -> Result<Vec<grammar::Entry>, LintError> {
    rules::globs(&doc.files)?;
    for grammar in &doc.grammars {
        rules::globs(&grammar.files)?;
    }
    Ok(doc.grammars.iter().map(grammar::Entry::new).collect())
}

impl Linter {
    /// Fully check every rule against every grammar it selects, without input filtering.
    ///
    /// # Panics
    /// Panics if an internal grammar preparation invariant is broken.
    pub fn load(docs: Vec<Doc>) -> Result<Self, LintError> {
        Self::prepare(docs, None)
    }

    /// Check grammar-independent data for every rule, including document and grammar globs.
    /// Load grammar bytes and check queries, captures, `same` pairs, scope kinds and
    /// nesting kinds only for the rules and grammars these paths and test flags need.
    /// Unused grammar bytes are not read. [`Self::load`] remains the full check;
    /// rule vectors run it on all built-in data.
    ///
    /// Within each document, all grammar-independent data is checked before any query
    /// is compiled, so this can name a different first error than [`Self::load`]
    /// for the same bad data.
    /// [`Self::lint`] may reuse new bytes or changed lines, but not new path/test selectors.
    ///
    /// # Panics
    /// Panics if a compiler worker cannot start or panics, or an internal grammar
    /// preparation invariant is broken.
    pub fn load_for(docs: Vec<Doc>, inputs: &[Input]) -> Result<Self, LintError> {
        Self::prepare(docs, Some(inputs))
    }

    fn prepare(docs: Vec<Doc>, inputs: Option<&[Input]>) -> Result<Self, LintError> {
        let docs = docs
            .into_iter()
            .enumerate()
            .map(|(document, doc)| {
                let source = doc.source.clone();
                let load = || {
                    let mut grammars = grammar_entries(&doc)?;
                    let rules = if let Some(inputs) = inputs {
                        let mut rules = rules::load(&doc.text, &grammars, true)?;
                        let mut plan = SelectionPlan::default();
                        plan.select_doc(document, &doc.files, &grammars, &rules, inputs);
                        for (index, (entry, data)) in
                            grammars.iter_mut().zip(doc.grammars).enumerate()
                        {
                            if plan.grammars.contains(&(document, index)) {
                                entry.loaded = Some(grammar::load(data)?);
                            }
                        }
                        let pairs: Vec<_> = plan
                            .rules
                            .iter()
                            .map(|&(_, rule, grammar)| (rule, grammar))
                            .collect();
                        rules::compile_selected(&mut rules, &grammars, &pairs)?;
                        rules
                    } else {
                        for (entry, data) in grammars.iter_mut().zip(doc.grammars) {
                            entry.loaded = Some(grammar::load(data)?);
                        }
                        rules::load(&doc.text, &grammars, false)?
                    };
                    Ok(LoadedDoc {
                        files: doc.files,
                        grammars,
                        rules,
                    })
                };
                load().map_err(|mut e: LintError| {
                    e.message = format!("{}: {}", source, e.message);
                    e
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            docs,
            prepared: inputs
                .map(|inputs| inputs.iter().map(|i| (i.path.clone(), i.test)).collect()),
        })
    }

    // Public only so integration tests can observe selective preparation.
    #[doc(hidden)]
    pub fn loaded_grammar_names(&self) -> Vec<&str> {
        self.docs
            .iter()
            .flat_map(|doc| &doc.grammars)
            .filter(|g| g.loaded.is_some())
            .map(|g| g.name.as_str())
            .collect()
    }

    /// Number of prepared main queries (not their relation queries).
    // Public only so integration tests can observe selective preparation.
    #[doc(hidden)]
    pub fn compiled_query_count(&self) -> usize {
        self.docs
            .iter()
            .flat_map(|doc| &doc.rules)
            .flat_map(|r| &r.queries)
            .filter(|q| q.is_some())
            .count()
    }

    pub fn ids(&self) -> BTreeSet<String> {
        self.docs
            .iter()
            .flat_map(|doc| doc.rules.iter().map(|r| r.data.id.clone()))
            .collect()
    }

    /// Check inputs using the prepared rules and grammars.
    ///
    /// # Panics
    /// Panics if any input's path and test flag were not prepared by [`Self::load_for`],
    /// or an internal grammar/query preparation invariant is broken. Recreate the
    /// linter with all input selectors before linting. [`Self::load`] has no input restriction.
    pub fn lint(&mut self, inputs: &[Input], known: &BTreeSet<String>, limits: &Limits) -> Report {
        self.lint_with(inputs, known, limits, &[])
    }

    /// [`Self::lint`] with the checked `lint.ignore` entries of the repository config.
    /// Check the entries with [`path_ignores`] first.
    ///
    /// # Panics
    /// Panics as [`Self::lint`] does.
    pub fn lint_with(
        &mut self,
        inputs: &[Input],
        known: &BTreeSet<String>,
        limits: &Limits,
        path_ignores: &[PathIgnore],
    ) -> Report {
        if let Some(prepared) = &self.prepared {
            assert!(
                inputs
                    .iter()
                    .all(|i| prepared.contains(&(i.path.clone(), i.test))),
                "Lint input selection was not prepared. Call Linter::load_for with every path and test flag before linting."
            );
        }
        let known: BTreeSet<_> = known
            .iter()
            .cloned()
            .chain(self.ids())
            .chain(ENGINE_IDS.iter().map(|s| s.to_string()))
            .collect();
        let mut report = Report::default();
        'inputs: for input in inputs {
            if expired(limits.deadline) {
                report.cut = Some(input.path.clone());
                break;
            }
            let renamed_from = input.renamed_from.as_ref().map(|(path, test)| Input {
                path: path.clone(),
                bytes: Vec::new(),
                changed: None,
                test: *test,
                renamed_from: None,
            });
            let mut hits = Vec::new();
            let mut input_report = Report::default();
            let mut budget = limits.query;
            let mut incomplete = false;
            let mut oversized_error = false;
            let mut oversized_advice = false;
            let mut oversized_text = false;
            for doc in &mut self.docs {
                if expired(limits.deadline) {
                    report.cut = Some(input.path.clone());
                    break 'inputs;
                }
                if !adlc_paths::glob::any_match(&doc.files, &input.path) {
                    continue;
                }
                let source = renamed_from
                    .as_ref()
                    .filter(|source| adlc_paths::glob::any_match(&doc.files, &source.path));
                let grammar_index = doc
                    .grammars
                    .iter()
                    .position(|g| adlc_paths::glob::any_match(&g.files, &input.path));
                let structural = grammar_index.is_some_and(|i| {
                    doc.rules
                        .iter()
                        .any(|r| r.data.needs_grammar(input, &doc.grammars[i].name))
                });
                let tree = if structural {
                    if std::str::from_utf8(&input.bytes).is_err() {
                        incomplete = true;
                        None
                    } else {
                        let (parse_budget, capped) = deadline_budget(limits.parse, limits.deadline);
                        if expired(limits.deadline) {
                            report.cut = Some(input.path.clone());
                            break 'inputs;
                        }
                        let tree = doc.grammars[grammar_index.expect("selected grammar")]
                            .loaded.as_mut().expect(
                                "Internal lint error: missing prepared grammar. Rebuild the linter with Linter::load_for and repeat linting."
                            )
                            .parse(&input.bytes, parse_budget);
                        if tree.is_none() && capped {
                            report.cut = Some(input.path.clone());
                            break 'inputs;
                        }
                        incomplete |= tree.is_none();
                        tree
                    }
                } else {
                    None
                };
                for rule in &doc.rules {
                    if expired(limits.deadline) {
                        report.cut = Some(input.path.clone());
                        break 'inputs;
                    }
                    if !rule.data.applies(input) {
                        continue;
                    }
                    if rule.data.query.is_some() || rule.data.nesting.is_some() {
                        let (Some(tree), Some(index)) = (&tree, grammar_index) else {
                            continue;
                        };
                        if !rule.data.needs_grammar(input, &doc.grammars[index].name) {
                            continue;
                        }
                        let (mut rule_budget, capped) = deadline_budget(budget, limits.deadline);
                        let initial = rule_budget;
                        let result = if rule.data.query.is_some() {
                            let query = rule.queries[index].as_ref().expect(
                                "Internal lint error: missing prepared query. Rebuild the linter with Linter::load_for and repeat linting."
                            );
                            query.run(&rule.data, tree, input, &mut rule_budget)
                        } else {
                            query::nesting(&rule.data, tree, input, &mut rule_budget)
                        };
                        budget = budget.saturating_sub(initial.saturating_sub(rule_budget));
                        if result.is_err() && capped {
                            report.cut = Some(input.path.clone());
                            break 'inputs;
                        }
                        match result {
                            Ok(found) => hits.extend(found),
                            Err(()) => incomplete = true,
                        }
                    } else if input.bytes.len() > limits.text_bytes && rule.data.pattern.is_some() {
                        oversized_text = true;
                        if !source.is_some_and(|source| rule.data.applies(source)) {
                            match rule.data.severity {
                                Severity::Error => oversized_error = true,
                                Severity::Advice => oversized_advice = true,
                            }
                        }
                    } else {
                        hits.extend(rule.text.run(&rule.data, input));
                    }
                }
            }
            if expired(limits.deadline) {
                report.cut = Some(input.path.clone());
                break;
            }
            if ignores::file_changed(input) {
                if incomplete {
                    hits.push(incomplete_hit(
                        input,
                        Severity::Error,
                        "Syntax checks did not finish.",
                    ));
                }
                if oversized_error || oversized_advice {
                    hits.push(incomplete_hit(
                        input,
                        if oversized_error {
                            Severity::Error
                        } else {
                            Severity::Advice
                        },
                        "Text checks exceeded the file-size limit; split the file and retry.",
                    ));
                }
                if oversized_text {
                    input_report.skipped.push(Skipped {
                        path: input.path.clone(),
                        reason:
                            "Text checks exceeded the file-size limit; split the file and retry."
                                .into(),
                    });
                }
            }
            ignores::apply(input, hits, &known, path_ignores, &mut input_report);
            if expired(limits.deadline) {
                report.cut = Some(input.path.clone());
                break;
            }
            report.findings.append(&mut input_report.findings);
            report.ignores.append(&mut input_report.ignores);
            report.listed.append(&mut input_report.listed);
            report.skipped.append(&mut input_report.skipped);
        }
        report.sort();
        report
    }
}

fn expired(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|deadline| adlc_base::clock::now() >= deadline)
}

fn deadline_budget(budget: Duration, deadline: Option<Instant>) -> (Duration, bool) {
    let left = deadline.map(|deadline| deadline.saturating_duration_since(adlc_base::clock::now()));
    (
        left.map_or(budget, |left| budget.min(left)),
        left.is_some_and(|left| left < budget),
    )
}

fn incomplete_hit(input: &Input, severity: Severity, message: &str) -> report::Hit {
    report::Hit {
        finding: Finding {
            rule: "lint-incomplete".into(),
            severity,
            path: input.path.clone(),
            line: 1,
            column: 1,
            message: message.into(),
            fix: "Split the file into smaller files, then repeat the check.".into(),
        },
        end_line: usize::MAX,
        listed: false,
    }
}

/// Own ignores and `listed` common findings, without loading a grammar.
pub fn listing(path: &str, text: &str, changed: &BTreeSet<usize>) -> Vec<Listed> {
    let input = Input {
        renamed_from: None,
        path: path.into(),
        bytes: text.as_bytes().to_vec(),
        changed: Some(changed.clone()),
        test: false,
    };
    let mut out: Vec<_> = ignores::scan(path, &input.bytes)
        .into_iter()
        .filter(|i| ignores::relevant(i, &input))
        .map(|i| Listed {
            kind: "adlc-lint".into(),
            path: i.path,
            line: i.line,
            rule: None,
            rules: i.rules,
            target: Some(i.target),
            scope: Some(i.scope),
            reason: Some(i.reason),
        })
        .collect();
    // The embedded document is checked by the same loader as caller-supplied data.
    let mut linter = Linter::load(vec![Doc {
        source: "common".into(),
        text: COMMON_RULES.into(),
        files: vec!["**".into()],
        grammars: vec![],
    }])
    .expect("valid embedded common rules");
    for finding in linter
        .lint(&[input], &BTreeSet::new(), &Limits::default())
        .listed
    {
        out.push(Listed {
            kind: "other-tool".into(),
            path: finding.path,
            line: finding.line,
            rule: Some(finding.rule),
            rules: vec![],
            target: None,
            scope: None,
            reason: None,
        });
    }
    out.sort_by(|a, b| {
        (&a.path, a.line, &a.rule, &a.rules).cmp(&(&b.path, b.line, &b.rule, &b.rules))
    });
    out
}

pub(crate) fn location(bytes: &[u8], offset: usize) -> (usize, usize) {
    let offset = offset.min(bytes.len());
    let prefix = &bytes[..offset];
    let line = prefix.iter().filter(|b| **b == b'\n').count() + 1;
    let start = prefix
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |n| n + 1);
    let column = String::from_utf8_lossy(&prefix[start..]).chars().count() + 1;
    (line, column)
}
