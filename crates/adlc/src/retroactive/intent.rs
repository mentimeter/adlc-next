use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const FILLER: &[&str] = &[
    "wip", "fix", "update", "changes", "tweak", "cleanup", "temp", "misc", "more", "again",
];

/// The marker after author text that the intent question cuts.
pub const CUT: &str = "…";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub message: String,
    pub author: String,
    #[serde(default)]
    pub author_type: String,
    pub merge: bool,
}
#[derive(Debug, Serialize)]
pub struct Intent {
    pub source: &'static str,
    pub words: Vec<String>,
}

fn cap(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(limit)
        .collect()
}
fn without_comments(text: &str) -> String {
    let mut rest = text;
    let mut result = String::new();
    while let Some((before, after)) = rest.split_once("<!--") {
        result.push_str(before);
        result.push(' ');
        let Some((_, tail)) = after.split_once("-->") else {
            return result;
        };
        rest = tail;
    }
    result.push_str(rest);
    result
}
fn clean(text: &str) -> String {
    without_comments(text)
        .lines()
        .filter(|line| {
            let line = line.trim();
            let lower = line.to_ascii_lowercase();
            !(line.starts_with('#')
                || ["- [", "* [", "+ ["].iter().any(|p| line.starts_with(p))
                || line.starts_with("https://")
                || line.starts_with("http://")
                || (line.starts_with('[') && line.ends_with(')'))
                || [
                    "closes #",
                    "fixes #",
                    "resolves #",
                    "close #",
                    "fix #",
                    "resolve #",
                ]
                .iter()
                .any(|p| lower.starts_with(p))
                || line.split_once(':').is_some_and(|(key, _)| {
                    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                }))
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// The conventional commit prefix of `subject`, as its type and the text after the prefix.
fn conventional(subject: &str) -> Option<(&str, &str)> {
    let trimmed = subject.trim_start();
    let (head, rest) = trimmed.split_once(": ")?;
    let head = head.strip_suffix('!').unwrap_or(head);
    let kind = match head.split_once('(') {
        Some((kind, scope)) if scope.ends_with(')') && scope.len() > 1 => kind,
        Some(_) => return None,
        None => head,
    };
    const TYPES: &[&str] = &[
        "feat", "fix", "docs", "test", "refactor", "perf", "ci", "build", "chore", "style",
        "revert",
    ];
    TYPES
        .iter()
        .any(|t| t.eq_ignore_ascii_case(kind))
        .then_some((kind, rest.trim_start()))
}
/// The subject without a conventional prefix such as `chore: `, `fix!: ` or `feat(core): `.
pub(crate) fn strip_prefix(subject: &str) -> &str {
    match conventional(subject) {
        Some((_, rest)) => rest,
        None => subject.trim_start(),
    }
}
/// The conventional commit type of `subject`, such as `feat` or `fix`, in lower case.
pub(crate) fn conventional_type(subject: &str) -> Option<String> {
    conventional(subject).map(|(kind, _)| kind.to_ascii_lowercase())
}
/// The text with a conventional prefix removed from its first line only.
fn without_prefix(text: &str) -> String {
    match text.split_once('\n') {
        Some((first, rest)) => format!("{}\n{rest}", strip_prefix(first)),
        None => strip_prefix(text).to_string(),
    }
}
fn eligible(commit: &Commit) -> bool {
    !commit.merge
        && commit.author_type != "Bot"
        && !commit.author.contains("[bot]")
        && !["fixup!", "squash!", "Merge"]
            .iter()
            .any(|p| commit.message.starts_with(p))
}
fn words(text: &str) -> Vec<String> {
    clean(text)
        .split(|c: char| !c.is_alphabetic())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() >= 3 && !FILLER.contains(&word.as_str()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
pub fn decide(title: &str, body: &str, commits: &[Commit]) -> Intent {
    let pr = words(&format!(
        "{}\n{}",
        without_prefix(&cap(title, 200)),
        cap(body, 4_000)
    ));
    if pr.len() >= 5 {
        return Intent {
            source: "pull-request",
            words: pr,
        };
    }
    let messages = commits
        .iter()
        .take(50)
        .filter(|c| eligible(c))
        .map(|c| without_prefix(&cap(&c.message, 600)))
        .collect::<Vec<_>>()
        .join("\n");
    let commits = words(&messages);
    if commits.len() >= 5 {
        Intent {
            source: "commits",
            words: commits,
        }
    } else {
        Intent {
            source: "none",
            words: if commits.is_empty() { pr } else { commits },
        }
    }
}

pub fn file(title: &str, body: &str, commits: &[Commit]) -> String {
    quoted_file(title, body, commits, false)
}

/// The judge sees all messages, including merge, bot and fixup commits.
pub(crate) fn start_file(title: &str, body: &str, commits: &[Commit]) -> String {
    quoted_file(title, body, commits, true)
}

fn quoted_file(title: &str, body: &str, commits: &[Commit], all: bool) -> String {
    let known = adlc_evidence::known_from_env();
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    let mut result = String::new();
    for text in std::iter::once(cap(title, 200))
        .chain(std::iter::once(cap(body, 4_000)))
        .chain(
            commits
                .iter()
                .take(50)
                .filter(|c| all || eligible(c))
                .map(|c| cap(&c.message, 600)),
        )
    {
        for line in adlc_evidence::scrub(&text, &known).lines() {
            let line = format!("> {line}\n");
            if result.len() + line.len() > 16 * 1024 {
                return result;
            }
            result.push_str(&line);
        }
    }
    result
}
