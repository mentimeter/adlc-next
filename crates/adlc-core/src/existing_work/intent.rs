use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const FILLER: &[&str] = &[
    "wip", "fix", "update", "changes", "tweak", "cleanup", "temp", "misc", "more", "again",
];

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
    let pr = words(&format!("{}\n{}", cap(title, 200), cap(body, 4_000)));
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
        .map(|c| cap(&c.message, 600))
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
    file_with_request(None, title, body, commits)
}

pub(crate) fn file_with_request(
    request: Option<&str>,
    title: &str,
    body: &str,
    commits: &[Commit],
) -> String {
    let known: Vec<String> = ["GH_TOKEN", "GITHUB_TOKEN", "AI_GATEWAY_API_KEY"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .filter(|s| !s.is_empty())
        .collect();
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    let mut result = String::new();
    let request = request.into_iter().flat_map(|text| {
        [
            "Request (the person's own words):".into(),
            cap(text, 4_000),
            "Pull request and commit context:".into(),
        ]
    });
    for text in request
        .chain(std::iter::once(cap(title, 200)))
        .chain(std::iter::once(cap(body, 4_000)))
        .chain(
            commits
                .iter()
                .take(50)
                .filter(|c| eligible(c))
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
