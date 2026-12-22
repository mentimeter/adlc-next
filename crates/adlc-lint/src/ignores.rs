use crate::{Finding, Ignore, Input, ListedFinding, PathIgnore, Report, Severity, report::Hit};
use std::collections::BTreeSet;

pub(crate) fn scan(path: &str, bytes: &[u8]) -> Vec<Ignore> {
    // Lossy decoding is only for comments. Text matchers still inspect the original bytes.
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<_> = text.lines().collect();
    let parsed: Vec<_> = lines.iter().map(|line| marker(line)).collect();
    let mut out = Vec::new();
    for (index, entry) in parsed.iter().enumerate() {
        let Some((at, body, mark)) = entry else {
            continue;
        };
        let (file, body) = if let Some(rest) = body.strip_prefix("adlc-lint-ignore-file") {
            (true, rest)
        } else {
            (
                false,
                body.strip_prefix("adlc-lint-ignore")
                    .expect("ignore marker"),
            )
        };
        let body = if *mark == "/*" {
            body.split_once("*/").map_or(body, |(body, _)| body)
        } else {
            body
        };
        let body = body.trim().trim_end_matches("-->").trim();
        let (rules, reason) = body.split_once(" -- ").unwrap_or((body, ""));
        let rules = rules
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        let target = if file || !lines[index][..*at].trim().is_empty() {
            index + 1
        } else {
            (index + 1..lines.len())
                .find(|i| {
                    !lines[*i].trim().is_empty()
                        && !parsed[*i].is_some_and(|(at, _, _)| lines[*i][..at].trim().is_empty())
                })
                .map_or(lines.len() + 1, |i| i + 1)
        };
        out.push(Ignore {
            path: path.into(),
            line: index + 1,
            target,
            scope: if file { "file" } else { "line" }.into(),
            rules,
            reason: reason.into(),
            used: false,
            paths: Vec::new(),
        });
    }
    out
}

fn marker(line: &str) -> Option<(usize, &str, &'static str)> {
    // Every marker holds this text. One search skips the comment scan of each other line, which
    // costs seconds on a file of several megabytes.
    if !line.contains("adlc-lint-ignore") {
        return None;
    }
    for (at, _) in line.char_indices() {
        for mark in ["//", "#", "/*", "<!--", "--", ";"] {
            if let Some(rest) = line[at..].strip_prefix(mark) {
                // A braced block comment can stand alone among element children.
                let prefix = line[..at].trim_end();
                let brace = (mark == "/*" && prefix.ends_with('{')).then(|| prefix.len() - 1);
                if brace.is_some_and(|start| line[..start].ends_with('`')) {
                    continue;
                }
                let start = if let Some(start) = brace.filter(|start| {
                    line[..*start]
                        .chars()
                        .next_back()
                        .is_none_or(|c| c.is_whitespace() || c == '>')
                }) {
                    start
                } else {
                    if at > 0
                        && brace.is_none()
                        && !line[..at]
                            .chars()
                            .next_back()
                            .is_some_and(char::is_whitespace)
                    {
                        continue;
                    }
                    at
                };
                let rest = rest.trim_start();
                for prefix in ["adlc-lint-ignore-file", "adlc-lint-ignore"] {
                    if rest.strip_prefix(prefix).is_some_and(|tail| {
                        tail.is_empty() || tail.starts_with(char::is_whitespace)
                    }) {
                        return Some((start, rest, mark));
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn line_changed(input: &Input, line: usize) -> bool {
    input
        .changed
        .as_ref()
        .is_none_or(|lines| lines.contains(&line))
}

pub(crate) fn file_changed(input: &Input) -> bool {
    input.changed.as_ref().is_none_or(|lines| !lines.is_empty())
}

pub(crate) fn relevant(ignore: &Ignore, input: &Input) -> bool {
    line_changed(input, ignore.line)
        || line_changed(input, ignore.target)
        || (ignore.scope == "file" && file_changed(input))
}

pub(crate) fn apply(
    input: &Input,
    hits: Vec<Hit>,
    known: &BTreeSet<String>,
    path_ignores: &[PathIgnore],
    report: &mut Report,
) {
    let covering: Vec<_> = path_ignores
        .iter()
        .filter(|ignore| adlc_paths::glob::any_match(&ignore.paths, &input.path))
        .collect();
    let mut covering_used = vec![false; covering.len()];
    let mut ignores = scan(&input.path, &input.bytes);
    let valid: Vec<_> = ignores
        .iter()
        .map(|ignore| {
            !ignore.rules.is_empty()
                && crate::reason::valid(&ignore.reason)
                && ignore
                    .rules
                    .iter()
                    .all(|id| !cannot_ignore(id) && known.contains(id))
        })
        .collect();
    for hit in hits {
        if hit.listed && hit.changed(input) {
            report.listed.push(ListedFinding {
                rule: hit.finding.rule.clone(),
                path: input.path.clone(),
                line: hit.finding.line,
            });
        }
        let mut suppressed = false;
        for (ignore, valid) in ignores.iter_mut().zip(&valid) {
            if *valid
                && !cannot_ignore(&hit.finding.rule)
                && ignore.rules.contains(&hit.finding.rule)
                && (ignore.scope == "file" || ignore.target == hit.finding.line)
            {
                ignore.used = true;
                suppressed = true;
            }
        }
        for (ignore, used) in covering.iter().zip(&mut covering_used) {
            if !cannot_ignore(&hit.finding.rule) && ignore.rules.contains(&hit.finding.rule) {
                *used = true;
                suppressed = true;
            }
        }
        if !suppressed && hit.changed(input) {
            report.findings.push(hit.finding);
        }
    }
    // Only an ignore already used by another finding may suppress unused advice.
    let mut unused_suppressed = vec![false; ignores.len()];
    let unused: Vec<_> = ignores
        .iter()
        .zip(&valid)
        .enumerate()
        .filter(|(_, (ignore, valid))| **valid && !ignore.used)
        .map(|(index, (ignore, _))| (index, ignore.line))
        .collect();
    for (index, line) in unused {
        for (ignore, valid) in ignores.iter().zip(&valid) {
            if *valid
                && ignore.used
                && ignore.rules.iter().any(|id| id == "ignore-unused")
                && (ignore.scope == "file" || ignore.target == line)
            {
                unused_suppressed[index] = true;
            }
        }
    }
    for (index, (ignore, valid)) in ignores.into_iter().zip(valid).enumerate() {
        if line_changed(input, ignore.line)
            && (!valid || (!ignore.used && !unused_suppressed[index]))
        {
            report.findings.push(Finding {
                rule: if valid { "ignore-unused" } else { "ignore-needs-reason" }.into(),
                severity: if valid { Severity::Advice } else { Severity::Error },
                path: input.path.clone(), line: ignore.line, column: 1,
                message: if valid { "This ignore suppresses no finding." } else { "This ignore needs a reason and known rule ids." }.into(),
                fix: if valid { "Remove the unused ignore." } else { "Name known rules and give a specific reason of at least four words and twenty characters." }.into(),
            });
        }
        if relevant(&ignore, input) {
            report.ignores.push(ignore);
        }
    }
    if file_changed(input) {
        for (ignore, used) in covering.into_iter().zip(covering_used) {
            report.ignores.push(Ignore {
                path: input.path.clone(),
                line: 0,
                target: 0,
                scope: "config".into(),
                rules: ignore.rules.clone(),
                reason: ignore.reason.clone(),
                used,
                paths: ignore.paths.clone(),
            });
        }
    }
}

pub(crate) fn cannot_ignore(id: &str) -> bool {
    matches!(id, "ignore-needs-reason" | "lint-incomplete")
}
