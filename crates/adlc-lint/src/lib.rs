//! Data-only lint rules over sandboxed syntax trees and raw text.
mod grammar;
mod ignores;
mod query;
mod reason;
mod report;
mod rules;
mod text;

pub use report::{Finding, Ignore, Listed, ListedFinding, Report, Severity, Skipped};
use std::{collections::BTreeSet, fmt, time::Duration};

pub const COMMON_RULES: &str = include_str!("../rules/common.json");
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
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            parse: Duration::from_secs(5),
            query: Duration::from_secs(5),
            text_bytes: 4 * 1024 * 1024,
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
    grammars: Vec<grammar::Loaded>,
    rules: Vec<rules::LoadedRule>,
}

pub struct Linter {
    docs: Vec<LoadedDoc>,
}

impl Linter {
    pub fn load(docs: Vec<Doc>) -> Result<Self, LintError> {
        let docs = docs
            .into_iter()
            .map(|doc| {
                let load = || {
                    rules::globs(&doc.files)?;
                    for grammar in &doc.grammars {
                        rules::globs(&grammar.files)?;
                    }
                    let grammars = doc
                        .grammars
                        .into_iter()
                        .map(grammar::Loaded::load)
                        .collect::<Result<Vec<_>, _>>()?;
                    let rules = rules::load(&doc.text, &grammars)?;
                    Ok(LoadedDoc {
                        files: doc.files,
                        grammars,
                        rules,
                    })
                };
                load().map_err(|mut e: LintError| {
                    e.message = format!("{}: {}", doc.source, e.message);
                    e
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { docs })
    }

    pub fn ids(&self) -> BTreeSet<String> {
        self.docs
            .iter()
            .flat_map(|doc| doc.rules.iter().map(|r| r.data.id.clone()))
            .collect()
    }

    pub fn lint(&mut self, inputs: &[Input], known: &BTreeSet<String>, limits: &Limits) -> Report {
        let known: BTreeSet<_> = known
            .iter()
            .cloned()
            .chain(self.ids())
            .chain(ENGINE_IDS.iter().map(|s| s.to_string()))
            .collect();
        let mut report = Report::default();
        for input in inputs {
            let mut hits = Vec::new();
            let mut budget = limits.query;
            let mut incomplete = false;
            let mut oversized = false;
            for doc in &mut self.docs {
                if !adlc_paths::glob::any_match(&doc.files, &input.path) {
                    continue;
                }
                let grammar_index = doc
                    .grammars
                    .iter()
                    .position(|g| adlc_paths::glob::any_match(&g.files, &input.path));
                let structural = grammar_index.is_some_and(|i| {
                    doc.rules.iter().any(|r| {
                        r.data.applies(input)
                            && (r.queries[i].is_some()
                                || (r.data.nesting.is_some()
                                    && r.data
                                        .grammars
                                        .as_ref()
                                        .is_none_or(|names| names.contains(&doc.grammars[i].name))))
                    })
                });
                let tree = if structural {
                    if std::str::from_utf8(&input.bytes).is_err() {
                        incomplete = true;
                        None
                    } else {
                        let tree = doc.grammars[grammar_index.expect("selected grammar")]
                            .parse(&input.bytes, limits.parse);
                        incomplete |= tree.is_none();
                        tree
                    }
                } else {
                    None
                };
                for rule in &doc.rules {
                    if !rule.data.applies(input) {
                        continue;
                    }
                    if rule.data.query.is_some() || rule.data.nesting.is_some() {
                        let (Some(tree), Some(index)) = (&tree, grammar_index) else {
                            continue;
                        };
                        if rule
                            .data
                            .grammars
                            .as_ref()
                            .is_some_and(|names| !names.contains(&doc.grammars[index].name))
                        {
                            continue;
                        }
                        let result = if let Some(query) = &rule.queries[index] {
                            query.run(&rule.data, tree, input, &mut budget)
                        } else {
                            query::nesting(&rule.data, tree, input, &mut budget)
                        };
                        match result {
                            Ok(found) => hits.extend(found),
                            Err(()) => incomplete = true,
                        }
                    } else if input.bytes.len() > limits.text_bytes && rule.data.pattern.is_some() {
                        oversized = true;
                    } else {
                        hits.extend(rule.text.run(&rule.data, input));
                    }
                }
            }
            if ignores::file_changed(input) {
                if incomplete {
                    hits.push(incomplete_hit(
                        input,
                        Severity::Error,
                        "Syntax checks did not finish.",
                    ));
                }
                if oversized {
                    hits.push(incomplete_hit(
                        input,
                        Severity::Advice,
                        "Text checks exceeded the file-size limit.",
                    ));
                    report.skipped.push(Skipped {
                        path: input.path.clone(),
                        reason:
                            "Text checks exceeded the file-size limit; split the file and retry."
                                .into(),
                    });
                }
            }
            ignores::apply(input, hits, &known, &mut report);
        }
        report.sort();
        report
    }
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
