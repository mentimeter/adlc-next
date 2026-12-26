//! Records of removed tests in a retroactive branch (contract §5, "`existing-test-change`").
//!
//! A retroactive run may remove a test that exists at the recorded head `H` only when a
//! record in `test-removals.json` names it, gives the blob at `H` and the removing commit,
//! shows the base and `HEAD` results with their logs, and gives an allowed reason. The
//! `tests` reviewer must then confirm that coverage stays.
use crate::manifest::Pack;
use crate::test_data::{self, TestData};
use adlc_signals::{Diff, Status};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::OnceLock;

/// The run-folder file that holds the removal records.
pub const FILE: &str = "test-removals.json";
/// The schema of [`FILE`].
pub const SCHEMA: &str = "adlc.test-removals/1";
/// The evidence entry that holds the tests reviewer's confirmations.
pub const CONFIRMATION_EVIDENCE: &str = "test-removal-confirmations";
/// The schema of [`Confirmed`].
pub const CONFIRMATION_SCHEMA: &str = "adlc.test-removal-confirmations/1";

/// Why a branch test could be removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasonKind {
    /// A semantic duplicate of another test that stays.
    Duplicate,
    /// Independently shown to be incorrect against the approved spec.
    Incorrect,
}

/// A test that fails a rule or proves the wrong behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRef {
    pub path: String,
    pub test: String,
}

/// The result of one run of the removed test, with its log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultLog {
    pub result: String,
    pub log: String,
}

/// The reason that the builder gives for a removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    pub kind: ReasonKind,
    pub detail: String,
    /// A quote from the approved spec, for an `incorrect` reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
}

/// One removed branch test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub path: String,
    pub test: String,
    pub blob: String,
    pub commit: String,
    pub base: ResultLog,
    pub head: ResultLog,
    pub reason: Reason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<TestRef>,
}

/// The contents of `test-removals.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Records {
    pub schema: String,
    #[serde(default)]
    pub removals: Vec<Removal>,
}

/// The tests reviewer's confirmation of one removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmation {
    pub path: String,
    pub test: String,
    pub confirmed: bool,
    #[serde(default)]
    pub reason: String,
}

/// The confirmation evidence record that the core writes for the review statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmed {
    pub schema: String,
    #[serde(default)]
    pub removals: Vec<Confirmation>,
}

/// One test that exists at `H` and is gone at `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RemovedTest {
    pub path: String,
    pub test: String,
}

/// Reads an optional string for a commit and path.
pub type PathLookup<'a> = &'a dyn Fn(&str, &str) -> Result<Option<String>, String>;
/// Answers a yes or no question about a commit.
pub type CommitCheck<'a> = &'a dyn Fn(&str) -> Result<bool, String>;
/// Answers a yes or no question about a commit and path.
pub type CommitPathCheck<'a> = &'a dyn Fn(&str, &str) -> Result<bool, String>;

/// The git facts that validation reads.
pub struct Facts<'a> {
    /// The blob id at `(commit, path)`, or `None` when the path is absent.
    pub blob: PathLookup<'a>,
    /// The text at `(commit, path)`, or `None` when the path is absent.
    pub text: PathLookup<'a>,
    /// Whether `commit` is in `H..HEAD`.
    pub commit_in_range: CommitCheck<'a>,
    /// Whether `commit` changes `path`.
    pub commit_touches: CommitPathCheck<'a>,
}

/// Parse `test-removals.json`.
pub fn parse_records(bytes: &[u8]) -> Result<Records, String> {
    let records: Records = serde_json::from_slice(bytes).map_err(|error| {
        format!(
            "`{FILE}` is not valid JSON for `{SCHEMA}`: {error}. Write the record with the fields of the schema, commit it, then call done."
        )
    })?;
    if records.schema != SCHEMA {
        return Err(format!(
            "`{FILE}` has schema `{}` instead of `{SCHEMA}`. Write the record with the fields of the schema, commit it, then call done.",
            records.schema
        ));
    }
    Ok(records)
}

/// Parse the confirmation evidence record.
pub fn parse_confirmed(bytes: &[u8]) -> Result<Confirmed, String> {
    let record: Confirmed = serde_json::from_slice(bytes)
        .map_err(|_| "The removal confirmation evidence is unreadable.".to_string())?;
    if record.schema != CONFIRMATION_SCHEMA {
        return Err("The removal confirmation evidence has an unknown schema.".into());
    }
    Ok(record)
}

fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).expect("test name pattern")
}

/// One test declaration in a file, with its normalised body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TestEntry {
    name: String,
    body: String,
}

/// The body inside the first `{...}` after `from`, skipping comments and strings.
fn braced_body(text: &str, from: usize) -> Option<&str> {
    let open = text[from..].find('{')? + from;
    let mut depth = 0usize;
    let mut chars = text[open..].char_indices().peekable();
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut line_comment = false;
    let mut block_comment = false;
    let mut previous = '\0';
    while let Some((offset, ch)) = chars.next() {
        let next = chars.peek().map(|(_, ch)| *ch);
        if line_comment {
            if ch == '\n' {
                line_comment = false;
            }
            continue;
        }
        if block_comment {
            if previous == '*' && ch == '/' {
                block_comment = false;
            }
            previous = ch;
            continue;
        }
        if let Some(end) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == end {
                quote = None;
            }
            continue;
        }
        if ch == '/' && next == Some('/') {
            line_comment = true;
            continue;
        }
        if ch == '/' && next == Some('*') {
            block_comment = true;
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Some(&text[open + 1..open + offset]);
            }
        }
    }
    None
}

/// The text from `from` until the `)` that closes a call already open.
fn call_tail(text: &str, from: usize) -> &str {
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    let mut escape = false;
    for (offset, ch) in text[from..].char_indices() {
        if let Some(end) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == end {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return &text[from..from + offset];
            }
        }
    }
    &text[from..]
}

fn replace_name(text: &str, name: &str) -> String {
    if name.trim().is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, found)) = rest.match_indices(name).next() {
        let before = rest[..at].chars().next_back();
        let after = rest[at + found.len()..].chars().next();
        let edge =
            |ch: Option<char>| ch.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$'));
        out.push_str(&rest[..at]);
        if edge(before) && edge(after) {
            out.push_str("<test>");
        } else {
            out.push_str(found);
        }
        rest = &rest[at + found.len()..];
    }
    out.push_str(rest);
    out
}

fn normalise_body(body: &str, name: &str) -> String {
    replace_name(body, name)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn entry(name: &str, body: &str) -> TestEntry {
    TestEntry {
        name: name.to_owned(),
        body: normalise_body(body, name),
    }
}

fn rust_entries(text: &str) -> Vec<TestEntry> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        rx(r#"(?s)#\[\s*(?:[A-Za-z_][A-Za-z0-9_]*::)*test\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"#)
    });
    rx.captures_iter(text)
        .filter_map(|capture| {
            let name = capture.get(1)?.as_str();
            let body = braced_body(text, capture.get(0)?.end()).unwrap_or_default();
            Some(entry(name, body))
        })
        .collect()
}

fn python_entries(text: &str) -> Vec<TestEntry> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| rx(r"(?m)^\s*(?:async\s+)?def\s+(test[A-Za-z0-9_]*)\s*\("));
    rx.captures_iter(text)
        .filter_map(|capture| {
            let name = capture.get(1)?.as_str();
            let line_start = text[..capture.get(0)?.start()]
                .rfind('\n')
                .map_or(0, |at| at + 1);
            let indent = text[line_start..]
                .chars()
                .take_while(|ch| *ch == ' ' || *ch == '\t')
                .count();
            let def_end = capture.get(0)?.end();
            let body_start = text[def_end..]
                .find('\n')
                .map_or(text.len(), |at| def_end + at + 1);
            let mut body_end = text.len();
            let mut at = body_start;
            while at < text.len() {
                let line_end = text[at..].find('\n').map_or(text.len(), |pos| at + pos + 1);
                let line = &text[at..line_end];
                let trim = line.trim();
                if !trim.is_empty() {
                    let own = line
                        .chars()
                        .take_while(|ch| *ch == ' ' || *ch == '\t')
                        .count();
                    if own <= indent {
                        body_end = at;
                        break;
                    }
                }
                at = line_end;
            }
            Some(entry(name, &text[body_start..body_end]))
        })
        .collect()
}

fn go_entries(text: &str) -> Vec<TestEntry> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX
        .get_or_init(|| rx(r"(?m)^\s*func\s+((?:Test|Benchmark|Example|Fuzz)[A-Za-z0-9_]*)\s*\("));
    rx.captures_iter(text)
        .filter_map(|capture| {
            let name = capture.get(1)?.as_str();
            let body = braced_body(text, capture.get(0)?.end()).unwrap_or_default();
            Some(entry(name, body))
        })
        .collect()
}

fn js_entries(text: &str) -> Vec<TestEntry> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        rx(r#"(?m)\b(?:it|test|specify|fit|xit|xtest|xspecify)(?:\s*\.\s*[A-Za-z_][A-Za-z0-9_]*)*\s*\(\s*(['"`])([^'"`\n]+)['"`]"#)
    });
    rx.captures_iter(text)
        .filter_map(|capture| {
            let name = capture.get(2)?.as_str();
            let body = call_tail(text, capture.get(0)?.end());
            Some(entry(name, body))
        })
        .collect()
}

/// The matched text from `from` to the `end` that closes its block, by Ruby keywords.
fn ruby_end_body(text: &str, from: usize) -> &str {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let word = WORD.get_or_init(|| rx(r"\b(?:do|def|if|unless|case|begin|while|until|for|end)\b"));
    let mut depth = 1usize;
    for found in word.find_iter(&text[from..]) {
        let keyword = found.as_str();
        if keyword == "end" {
            depth -= 1;
            if depth == 0 {
                return &text[from..from + found.start()];
            }
        } else {
            depth += 1;
        }
    }
    &text[from..]
}

fn ruby_entries(text: &str) -> Vec<TestEntry> {
    static STRING: OnceLock<Regex> = OnceLock::new();
    static METHOD: OnceLock<Regex> = OnceLock::new();
    let string = STRING.get_or_init(|| {
        rx(r#"(?m)\b(?:it|specify|scenario|example|test)\s*(?:\(?\s*)?(['"])([^'"\n]+)['"]"#)
    });
    let method = METHOD.get_or_init(|| rx(r"(?m)^\s*def\s+(test_[A-Za-z0-9_]+)\b"));
    let mut entries = Vec::new();
    for capture in string.captures_iter(text) {
        let Some(name) = capture.get(2) else {
            continue;
        };
        let after = capture.get(0).unwrap().end();
        let trimmed = text[after..].trim_start();
        let start = after + (text[after..].len() - trimmed.len());
        let body = if trimmed.starts_with('{') {
            braced_body(text, start).unwrap_or_default()
        } else if trimmed.starts_with("do") {
            ruby_end_body(text, start + 2)
        } else {
            ""
        };
        entries.push(entry(name.as_str(), body));
    }
    for capture in method.captures_iter(text) {
        let Some(name) = capture.get(1) else {
            continue;
        };
        let body = ruby_end_body(text, capture.get(0).unwrap().end());
        entries.push(entry(name.as_str(), body));
    }
    entries
}

fn test_entries(packs: &[Pack], path: &str, text: &str) -> Vec<TestEntry> {
    match packs
        .iter()
        .find(|pack| pack.is_test(path))
        .map(|pack| pack.id.as_str())
    {
        Some("rust") => rust_entries(text),
        Some("python") => python_entries(text),
        Some("go") => go_entries(text),
        Some("typescript") => js_entries(text),
        Some("ruby") => ruby_entries(text),
        _ => Vec::new(),
    }
}

/// The result of matching the tests of a moved test file to those of its old path by
/// normalised body: how many tests the new file has, and how many of them match a test of
/// the old file, one for one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BodyMatch {
    pub tests: usize,
    pub matched: usize,
}

/// Match the tests of `new_path` at `new_text` against those of its old path `old_path` at
/// `old_text` by normalised body, ignoring whitespace and the test name (contract §5,
/// "`existing-test-change`"; contract §6, "`base-proof`").
pub fn matched_test_bodies(
    packs: &[Pack],
    old_path: &str,
    old_text: &str,
    new_path: &str,
    new_text: &str,
) -> BodyMatch {
    let old = test_entries(packs, old_path, old_text);
    let new = test_entries(packs, new_path, new_text);
    let mut used = vec![false; old.len()];
    let mut matched = 0;
    for next in &new {
        if let Some(index) = old
            .iter()
            .enumerate()
            .position(|(index, entry)| !used[index] && same_body(entry, next))
        {
            used[index] = true;
            matched += 1;
        }
    }
    BodyMatch {
        tests: new.len(),
        matched,
    }
}

/// The test names in `text` for the pack that owns `path`, sorted and deduplicated.
pub fn test_names(packs: &[Pack], path: &str, text: &str) -> Vec<String> {
    let names: BTreeSet<String> = test_entries(packs, path, text)
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    names.into_iter().collect()
}

/// Whether a test body is the same as another, after normalising the test name.
fn same_body(old: &TestEntry, new: &TestEntry) -> bool {
    old.body == new.body
}

/// Whether `wanted` names `name`, also when `name` has a module prefix.
pub fn names_test(name: &str, wanted: &str) -> bool {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return false;
    }
    name == wanted
        || name.rsplit("::").next().is_some_and(|leaf| leaf == wanted)
        || wanted.rsplit("::").next().is_some_and(|leaf| name == leaf)
}

fn name_parts(name: &str) -> bool {
    !name.trim().is_empty()
}

/// The tests that `diff` removes from test files that exist at its base commit. A test that
/// is renamed with the same body, in the same file or in a git rename, is an edit.
pub fn removed_tests(diff: &Diff, packs: &[Pack], data: &TestData) -> Vec<RemovedTest> {
    let is_test = |path: &str| test_data::is_test_or_data(packs, data, path);
    let mut removed = Vec::new();
    for file in &diff.files {
        let old_path = file.status.renamed_from().unwrap_or(&file.path);
        if !is_test(old_path) && !is_test(&file.path) {
            continue;
        }
        let Some(old_text) = file.old.as_deref() else {
            continue;
        };
        let old_entries = test_entries(packs, old_path, old_text);
        if old_entries.is_empty() {
            continue;
        }
        let new_entries = match file.status {
            Status::Deleted => Vec::new(),
            _ => file
                .new
                .as_deref()
                .map(|new_text| test_entries(packs, &file.path, new_text))
                .unwrap_or_default(),
        };
        let kept_names: BTreeSet<&str> = new_entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        let mut new_unmatched: Vec<&TestEntry> = new_entries
            .iter()
            .filter(|new_entry| {
                !old_entries
                    .iter()
                    .any(|old_entry| old_entry.name == new_entry.name)
            })
            .collect();
        for old_entry in &old_entries {
            if kept_names.contains(old_entry.name.as_str()) {
                continue;
            }
            if let Some(index) = new_unmatched
                .iter()
                .position(|new_entry| same_body(old_entry, new_entry))
            {
                new_unmatched.remove(index);
                continue;
            }
            removed.push(RemovedTest {
                path: old_path.to_owned(),
                test: old_entry.name.clone(),
            });
        }
    }
    removed.sort();
    removed.dedup();
    removed
}

fn matching_removed<'a>(
    removed: &'a [RemovedTest],
    path: &str,
    test: &str,
) -> Option<&'a RemovedTest> {
    removed
        .iter()
        .find(|entry| entry.path == path && names_test(&entry.test, test))
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

/// Check every removal record against the tests that the diff removed and the git facts.
/// Each returned string names one problem, in record order.
pub fn validate(
    records: &Records,
    removed: &[RemovedTest],
    recorded_head: &str,
    head: &str,
    packs: &[Pack],
    approved_spec: &str,
    facts: &Facts<'_>,
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut matched: BTreeSet<&str> = BTreeSet::new();
    for entry in removed {
        if !records
            .removals
            .iter()
            .any(|record| record.path == entry.path && names_test(&entry.test, &record.test))
        {
            problems.push(format!(
                "The branch test `{}` in `{}` was removed without a record in `{FILE}`. Add one record for it, commit it, then call done.",
                entry.test, entry.path
            ));
        }
    }
    for record in &records.removals {
        let label = format!("`{}` in `{}`", record.test, record.path);
        if !valid_path(&record.path)
            || record.test.trim().is_empty()
            || record.blob.trim().is_empty()
            || record.commit.trim().is_empty()
        {
            problems.push(format!(
                "The removal record for {label} is missing its path, test name, blob id at the recorded head or removing commit. Complete the record, commit it, then call done."
            ));
            continue;
        }
        let Some(entry) = matching_removed(removed, &record.path, &record.test) else {
            problems.push(format!(
                "The removal record for {label} does not name a test that `{recorded_head}` has and `HEAD` lacks. Correct the path and test name, commit the record, then call done."
            ));
            continue;
        };
        if !matched.insert(entry.test.as_str()) {
            problems.push(format!(
                "The removal record for {label} repeats another record for the same removal. Keep one record for it, commit the record, then call done."
            ));
        }
        match (facts.blob)(recorded_head, &record.path) {
            Ok(Some(blob)) if blob == record.blob => {}
            Ok(Some(blob)) => problems.push(format!(
                "The removal record for {label} gives blob `{}`, but the blob at the recorded head is `{blob}`. Correct the blob id, commit the record, then call done.",
                record.blob
            )),
            Ok(None) => problems.push(format!(
                "The removal record for {label} names a path that the recorded head does not have. Correct the path, commit the record, then call done."
            )),
            Err(error) => problems.push(format!(
                "Cannot read the blob for {label} at the recorded head: {error}"
            )),
        }
        match (facts.commit_in_range)(&record.commit) {
            Ok(true) => match (facts.commit_touches)(&record.commit, &record.path) {
                Ok(true) => {}
                Ok(false) => problems.push(format!(
                    "The removing commit `{}` in the removal record for {label} does not change `{}`. Name the commit that removes the test, commit the record, then call done.",
                    record.commit, record.path
                )),
                Err(error) => problems.push(format!(
                    "Cannot read the removing commit for {label}: {error}"
                )),
            },
            Ok(false) => problems.push(format!(
                "The removing commit `{}` in the removal record for {label} is not in `{recorded_head}..HEAD`. Name the commit that removes the test, commit the record, then call done.",
                record.commit
            )),
            Err(error) => problems.push(format!(
                "Cannot read the removing commit for {label}: {error}"
            )),
        }
        if record.base.result.trim().is_empty() || record.base.log.trim().is_empty() {
            problems.push(format!(
                "The removal record for {label} needs the base result and its log. Add both, commit the record, then call done."
            ));
        }
        if record.head.result.trim().is_empty() || record.head.log.trim().is_empty() {
            problems.push(format!(
                "The removal record for {label} needs the HEAD result and its log. Add both, commit the record, then call done."
            ));
        }
        if record.reason.detail.trim().is_empty() {
            problems.push(format!(
                "The removal record for {label} needs a reason that names why the test may go. Add the reason, commit the record, then call done."
            ));
        }
        match record.reason.kind {
            ReasonKind::Duplicate => {
                if record.replacement.is_none() {
                    problems.push(format!(
                        "The removal record for {label} says it is a duplicate, so it needs the replacement test that stays. Add `replacement`, commit the record, then call done."
                    ));
                }
            }
            ReasonKind::Incorrect => {
                let quoted = record
                    .reason
                    .spec
                    .as_deref()
                    .is_some_and(|quote| !quote.trim().is_empty());
                if !quoted {
                    problems.push(format!(
                        "The removal record for {label} says the test is incorrect against the approved spec, so it needs the `spec` quote it breaks. Add the quote, commit the record, then call done."
                    ));
                } else if let Some(quote) = &record.reason.spec
                    && !spec_contains(approved_spec, quote)
                {
                    problems.push(format!(
                        "The `spec` quote in the removal record for {label} is not in the approved spec. Quote the approved words, commit the record, then call done."
                    ));
                }
            }
        }
        if let Some(replacement) = &record.replacement {
            if !valid_path(&replacement.path) || !name_parts(&replacement.test) {
                problems.push(format!(
                    "The replacement test in the removal record for {label} needs a path and test name. Correct it, commit the record, then call done."
                ));
            } else if replacement.path == record.path && names_test(&entry.test, &replacement.test)
            {
                problems.push(format!(
                    "The replacement test in the removal record for {label} is the removed test itself. Name a test that stays, commit the record, then call done."
                ));
            } else {
                match (facts.text)(head, &replacement.path) {
                    Ok(Some(text)) => {
                        let names = test_names(packs, &replacement.path, &text);
                        if !names
                            .iter()
                            .any(|name| names_test(name, &replacement.test))
                            && !mentions_name(&text, &replacement.test)
                        {
                            problems.push(format!(
                                "The replacement test `{}` in `{}` from the removal record for {label} does not stay at HEAD. Name a test that stays, commit the record, then call done.",
                                replacement.test, replacement.path
                            ));
                        }
                    }
                    Ok(None) => problems.push(format!(
                        "The replacement test `{}` in `{}` from the removal record for {label} does not stay at HEAD. Name a test that stays, commit the record, then call done.",
                        replacement.test, replacement.path
                    )),
                    Err(error) => problems.push(format!(
                        "Cannot read the replacement test for {label}: {error}"
                    )),
                }
            }
        }
    }
    problems
}

fn spec_contains(spec: &str, quote: &str) -> bool {
    let squash = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let quote = squash(quote);
    !quote.is_empty() && squash(spec).contains(&quote)
}

fn mentions_name(text: &str, name: &str) -> bool {
    if name.trim().is_empty() {
        return false;
    }
    text.match_indices(name).any(|(at, found)| {
        let before = text[..at].chars().next_back();
        let after = text[at + found.len()..].chars().next();
        let edge =
            |ch: Option<char>| ch.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$'));
        edge(before) && edge(after)
    })
}

/// Check that the tests reviewer confirmed each removal and that every confirmation is for a
/// removal in the record.
pub fn validate_confirmations(
    confirmations: &[Confirmation],
    removals: &[Removal],
) -> Result<(), String> {
    let mut matched: BTreeSet<usize> = BTreeSet::new();
    for confirmation in confirmations {
        let found = removals.iter().enumerate().find(|(_, removal)| {
            confirmation.path == removal.path && names_test(&removal.test, &confirmation.test)
        });
        let Some((index, removal)) = found else {
            return Err(format!(
                "The confirmation for `{}` in `{}` names no recorded removal. Confirm exactly the entries in `branchTestRemovals`.",
                confirmation.test, confirmation.path
            ));
        };
        if !matched.insert(index) {
            return Err(format!(
                "The confirmation for `{}` in `{}` is repeated. Give one confirmation for each entry in `branchTestRemovals`.",
                removal.test, removal.path
            ));
        }
        if !confirmation.confirmed {
            return Err(format!(
                "reviewer.tests did not confirm that coverage stays after removing `{}` in `{}`.",
                removal.test, removal.path
            ));
        }
        if confirmation.reason.trim().is_empty() {
            return Err(format!(
                "The confirmation for `{}` in `{}` has no reason. Confirm that coverage stays and give the reason.",
                removal.test, removal.path
            ));
        }
    }
    for (index, removal) in removals.iter().enumerate() {
        if !matched.contains(&index) {
            return Err(format!(
                "reviewer.tests did not confirm that coverage stays after removing `{}` in `{}`. Add a `removalConfirmations` entry for each removal.",
                removal.test, removal.path
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;
    use adlc_signals::FileChange;

    fn packs() -> Vec<Pack> {
        manifest::builtin().unwrap().to_vec()
    }

    fn diff(path: &str, status: Status, old: Option<&str>, new: Option<&str>) -> Diff {
        Diff {
            files: vec![FileChange {
                path: path.into(),
                status,
                old: old.map(str::to_owned),
                new: new.map(str::to_owned),
                binary: false,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: false,
            }],
            ..Diff::default()
        }
    }

    #[test]
    fn removed_tests_cover_each_pack() {
        let packs = packs();
        let data = TestData::default();
        type Case<'a> = (
            &'a str,
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
            &'a [&'a str],
        );
        let cases: [Case; 14] = [
            (
                "rust function removed",
                "tests/a.rs",
                Some("#[test]\nfn keep() {}\n#[test]\nfn gone() {}\n"),
                Some("#[test]\nfn keep() {}\n"),
                &["gone"],
            ),
            (
                "python function removed",
                "tests/test_a.py",
                Some("def test_keep():\n    pass\n\ndef test_gone():\n    pass\n"),
                Some("def test_keep():\n    pass\n"),
                &["test_gone"],
            ),
            (
                "go function removed",
                "tests/a_test.go",
                Some("func TestKeep(t *testing.T) {}\nfunc TestGone(t *testing.T) {}\n"),
                Some("func TestKeep(t *testing.T) {}\n"),
                &["TestGone"],
            ),
            (
                "typescript test removed",
                "tests/a.test.ts",
                Some("it('keep', () => {});\nit('gone', () => {});\n"),
                Some("it('keep', () => {});\n"),
                &["gone"],
            ),
            (
                "ruby test removed",
                "spec/a_spec.rb",
                Some("it 'keep' do\nend\nit 'gone' do\nend\n"),
                Some("it 'keep' do\nend\n"),
                &["gone"],
            ),
            (
                "deleted test file",
                "tests/a.rs",
                Some("#[test]\nfn lost() {}\n"),
                None,
                &["lost"],
            ),
            (
                "pure rename keeps the test body",
                "tests/a.rs",
                Some("#[test]\nfn old_name() { assert_eq!(answer(), 42); }\n"),
                Some("#[test]\nfn new_name() { assert_eq!(answer(), 42); }\n"),
                &[],
            ),
            (
                "swap deletes one test and adds an unrelated one",
                "tests/a.rs",
                Some("#[test]\nfn a() { assert_eq!(answer(), 42); }\n"),
                Some("#[test]\nfn b() { assert_eq!(other(), 7); }\n"),
                &["a"],
            ),
            (
                "rename with a changed body is a removal",
                "tests/a.rs",
                Some("#[test]\nfn a() { assert_eq!(answer(), 42); }\n"),
                Some("#[test]\nfn b() { assert_eq!(answer(), 7); }\n"),
                &["a"],
            ),
            (
                "body edit keeps the test name",
                "tests/a.rs",
                Some("#[test]\nfn a() { assert_eq!(answer(), 42); }\n"),
                Some("#[test]\nfn a() { assert_eq!(answer(), 7); }\n"),
                &[],
            ),
            (
                "python pure rename keeps the body",
                "tests/test_a.py",
                Some("def test_old():\n    assert answer() == 42\n"),
                Some("def test_new():\n    assert answer() == 42\n"),
                &[],
            ),
            (
                "go pure rename keeps the body",
                "tests/a_test.go",
                Some("func TestOld(t *testing.T) { if answer() != 42 { t.Fatal() } }\n"),
                Some("func TestNew(t *testing.T) { if answer() != 42 { t.Fatal() } }\n"),
                &[],
            ),
            (
                "typescript pure rename keeps the body",
                "tests/a.test.ts",
                Some("it('old', () => { expect(answer()).toBe(42); });\n"),
                Some("it('new', () => { expect(answer()).toBe(42); });\n"),
                &[],
            ),
            (
                "ruby pure rename keeps the body",
                "spec/a_spec.rb",
                Some("it 'old' do\n  expect(answer).to eq(42)\nend\n"),
                Some("it 'new' do\n  expect(answer).to eq(42)\nend\n"),
                &[],
            ),
        ];
        for (name, path, old, new, expected) in cases {
            let status = if new.is_none() {
                Status::Deleted
            } else {
                Status::Modified
            };
            let removed = removed_tests(&diff(path, status, old, new), &packs, &data);
            let names: Vec<&str> = removed.iter().map(|entry| entry.test.as_str()).collect();
            assert_eq!(names, expected, "{name}");
        }
        let old = "#[test]\nfn old_name() { assert_eq!(answer(), 42); }\n";
        let new = "#[test]\nfn new_name() { assert_eq!(answer(), 42); }\n";
        let renamed = removed_tests(
            &diff(
                "tests/b.rs",
                Status::Renamed {
                    from: "tests/a.rs".into(),
                },
                Some(old),
                Some(new),
            ),
            &packs,
            &data,
        );
        assert!(renamed.is_empty(), "{renamed:?}");
    }

    #[test]
    fn matched_test_bodies_ignore_whitespace_and_test_name() {
        let packs = packs();
        let rows: [(&str, &str, &str, &str, &str, BodyMatch); 6] = [
            (
                "rust pure move with renamed test",
                "tests/old.rs",
                "#[test]\nfn old_name() {\n    assert_eq!(answer(), 42);\n}\n",
                "tests/new.rs",
                "#[test]\nfn new_name() { assert_eq!(answer(), 42); }\n",
                BodyMatch {
                    tests: 1,
                    matched: 1,
                },
            ),
            (
                "rust partial move with one new test",
                "tests/old.rs",
                "#[test]\nfn old() { assert_eq!(answer(), 42); }\n",
                "tests/new.rs",
                "#[test]\nfn old() { assert_eq!(answer(), 42); }\n#[test]\nfn added() { assert_eq!(other(), 7); }\n",
                BodyMatch {
                    tests: 2,
                    matched: 1,
                },
            ),
            (
                "rust changed body is not matched",
                "tests/old.rs",
                "#[test]\nfn old() { assert_eq!(answer(), 42); }\n",
                "tests/new.rs",
                "#[test]\nfn old() { assert_eq!(answer(), 7); }\n",
                BodyMatch {
                    tests: 1,
                    matched: 0,
                },
            ),
            (
                "typescript pure move keeps the body",
                "tests/a.test.ts",
                "it('old', () => {\n  expect(answer()).toBe(42);\n});\n",
                "tests/b.test.ts",
                "it('new', () => { expect(answer()).toBe(42); });\n",
                BodyMatch {
                    tests: 1,
                    matched: 1,
                },
            ),
            (
                "nextest duplicate body matches one old test",
                "tests/a.rs",
                "#[test]\nfn old() { assert_eq!(answer(), 42); }\n",
                "tests/b.rs",
                "#[test]\nfn first() { assert_eq!(answer(), 42); }\n#[test]\nfn second() { assert_eq!(answer(), 42); }\n",
                BodyMatch {
                    tests: 2,
                    matched: 1,
                },
            ),
            (
                "python pure move keeps the body",
                "tests/test_a.py",
                "def test_old():\n    assert answer() == 42\n",
                "tests/test_b.py",
                "def test_new():\n    assert answer() == 42\n",
                BodyMatch {
                    tests: 1,
                    matched: 1,
                },
            ),
        ];
        for (name, old_path, old, new_path, new, expected) in rows {
            assert_eq!(
                matched_test_bodies(&packs, old_path, old, new_path, new),
                expected,
                "{name}"
            );
        }
    }

    fn record(path: &str, test: &str, kind: ReasonKind, replacement: Option<TestRef>) -> Removal {
        Removal {
            path: path.into(),
            test: test.into(),
            blob: "blob".into(),
            commit: "c".repeat(40),
            base: ResultLog {
                result: "pass".into(),
                log: "base log".into(),
            },
            head: ResultLog {
                result: "pass".into(),
                log: "head log".into(),
            },
            reason: Reason {
                kind,
                detail: "Why".into(),
                spec: (kind == ReasonKind::Incorrect).then(|| "Approved words".into()),
            },
            replacement,
        }
    }

    #[test]
    fn validate_reports_each_missing_or_bad_field() {
        let packs = packs();
        let removed = vec![RemovedTest {
            path: "tests/a.rs".into(),
            test: "gone".into(),
        }];
        let blob = |_: &str, _: &str| Ok(Some("blob".to_string()));
        let text = |_: &str, _: &str| Ok(Some("#[test]\nfn keep() {}\n".to_string()));
        let in_range = |_: &str| Ok(true);
        let touches = |_: &str, _: &str| Ok(true);
        let good = Facts {
            blob: &blob,
            text: &text,
            commit_in_range: &in_range,
            commit_touches: &touches,
        };
        let ok = Records {
            schema: SCHEMA.into(),
            removals: vec![record(
                "tests/a.rs",
                "gone",
                ReasonKind::Duplicate,
                Some(TestRef {
                    path: "tests/a.rs".into(),
                    test: "keep".into(),
                }),
            )],
        };
        assert_eq!(
            validate(&ok, &removed, "H", "H", &packs, "Approved words", &good),
            Vec::<String>::new()
        );
        let rows: [(&str, Records, &str); 5] = [
            (
                "no record",
                Records {
                    schema: SCHEMA.into(),
                    removals: vec![],
                },
                "without a record",
            ),
            (
                "wrong blob",
                Records {
                    schema: SCHEMA.into(),
                    removals: vec![Removal {
                        blob: "other".into(),
                        ..record(
                            "tests/a.rs",
                            "gone",
                            ReasonKind::Duplicate,
                            Some(TestRef {
                                path: "tests/a.rs".into(),
                                test: "keep".into(),
                            }),
                        )
                    }],
                },
                "gives blob",
            ),
            (
                "duplicate without replacement",
                Records {
                    schema: SCHEMA.into(),
                    removals: vec![record("tests/a.rs", "gone", ReasonKind::Duplicate, None)],
                },
                "needs the replacement test",
            ),
            (
                "incorrect without spec quote",
                Records {
                    schema: SCHEMA.into(),
                    removals: vec![Removal {
                        reason: Reason {
                            kind: ReasonKind::Incorrect,
                            detail: "wrong".into(),
                            spec: None,
                        },
                        ..record("tests/a.rs", "gone", ReasonKind::Duplicate, None)
                    }],
                },
                "needs the `spec` quote",
            ),
            (
                "missing log",
                Records {
                    schema: SCHEMA.into(),
                    removals: vec![Removal {
                        base: ResultLog {
                            result: "pass".into(),
                            log: "".into(),
                        },
                        ..record(
                            "tests/a.rs",
                            "gone",
                            ReasonKind::Duplicate,
                            Some(TestRef {
                                path: "tests/a.rs".into(),
                                test: "keep".into(),
                            }),
                        )
                    }],
                },
                "base result and its log",
            ),
        ];
        for (name, records, expected) in rows {
            let problems = validate(
                &records,
                &removed,
                "H",
                "H",
                &packs,
                "Approved words",
                &good,
            );
            assert!(
                problems.iter().any(|problem| problem.contains(expected)),
                "{name}: {problems:?}"
            );
        }
    }

    #[test]
    fn validate_confirmations_requires_each_true_confirmation() {
        let removal = record("tests/a.rs", "gone", ReasonKind::Duplicate, None);
        let removals = vec![removal];
        let confirmation = |confirmed: bool, reason: &str| Confirmation {
            path: "tests/a.rs".into(),
            test: "gone".into(),
            confirmed,
            reason: reason.into(),
        };
        let ok = [confirmation(true, "The other test checks the same rows.")];
        assert!(validate_confirmations(&ok, &removals).is_ok());
        let rows: [(&str, Vec<Confirmation>, &str); 3] = [
            ("missing", vec![], "did not confirm"),
            (
                "false",
                vec![confirmation(false, "Not covered")],
                "did not confirm",
            ),
            (
                "blank reason",
                vec![confirmation(true, "  ")],
                "has no reason",
            ),
        ];
        for (name, confirmations, expected) in rows {
            let error = validate_confirmations(&confirmations, &removals).unwrap_err();
            assert!(error.contains(expected), "{name}: {error}");
        }
    }
}
