//! The text rules of team rule files that signals and the base-only reader
//! share (contract §11.2, "Team rules"): which words are imports, and where an
//! import points.

/// The name of a team rule file.
pub const RULE_FILE: &str = "REVIEW.md";

/// The import targets in rule text, in order: `@<path>.md` words outside code.
pub fn imports(text: &str) -> Vec<String> {
    let mut found = vec![];
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        // Drop inline code spans: every other backtick-delimited part.
        let prose = line.split('`').step_by(2).collect::<Vec<_>>().join(" ");
        for word in prose.split_whitespace() {
            let word = word.trim_start_matches(['(', '[', '"', '\'']);
            let Some(target) = word.strip_prefix('@') else {
                continue;
            };
            let target =
                target.trim_end_matches([',', ';', ':', '!', '?', ')', ']', '"', '\'', '.']);
            if target.len() > 3 && target.ends_with(".md") {
                found.push(target.to_string());
            }
        }
    }
    found
}

/// Resolve `target`, written in rule file `from`, to a repository path.
/// Refuses absolute paths, home paths and paths that leave the repository.
pub fn resolve(from: &str, target: &str) -> Option<String> {
    if target.starts_with('/')
        || target.starts_with('~')
        || target.contains('\\')
        || target.contains(':')
    {
        return None;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
