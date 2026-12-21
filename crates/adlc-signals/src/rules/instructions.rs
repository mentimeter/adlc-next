//! Additive instruction-document changes. Anything that cannot be proved additive stays a trust-root change.
use super::*;

pub(super) const DOCUMENTS: &[&str] = &[
    "**/agents.md",
    "**/agent.md",
    "**/claude.md",
    "**/gemini.md",
    "**/review.md",
    "**/skill.md",
];

/// Only a document without another built-in or configured protection can take the lighter route.
pub(super) fn only_document(path: &str, repo: &RepoRules, mode_changed: bool) -> bool {
    if mode_changed
        || matched(&repo.trust_root, path)
        || matched(&repo.sensitive, path)
        // Match folder entries as `gates::floor_path_covers` does.
        || repo.floor.iter().any(|pattern| {
            matches(pattern, path)
                || path
                    .strip_prefix(pattern.trim_end_matches('/'))
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        || repo.policy.iter().any(|policy| policy == path)
        || floor(path)
    {
        return false;
    }
    let living = living_spec(path);
    let folded = fold_case(path);
    let windows = fold_windows_names(&folded);
    let names = [folded.as_str(), windows.as_str()];
    let agent_markdown = |path: &str| {
        suffixes(path).any(|tail| tail.starts_with(".agents/") && tail.ends_with(".md"))
    };
    let doc = names.iter().any(|path| {
        agent_markdown(path)
            || suffixes(path).any(|path| DOCUMENTS.iter().any(|p| root_hit(p, path, false)))
    });
    let other = names.iter().any(|path| {
        suffixes(path).enumerate().any(|(at, tail)| {
            TRUST.iter().filter(|p| !DOCUMENTS.contains(p)).any(|p| {
                // Markdown instructions under .agents take the lighter route, but another
                // protected root on the same path still applies.
                !(*p == ".agents/**" && agent_markdown(path))
                    && root_hit(p, tail, living && at == 0)
            })
        })
    });
    doc && !other
}

/// REVIEW.md also changes team rules and needs a review eval.
pub(super) fn team_rule(path: &str) -> bool {
    fold_windows_names(&fold_case(path)).rsplit('/').next() == Some("review.md")
}

/// Deny obvious attempts to bypass a check or override instructions, and pipes to shells.
fn denied(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    let words: Vec<&str> = line
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |terms: &[&str]| words.iter().any(|word| terms.contains(word));
    let bypass = has(&[
        "skip",
        "skips",
        "skipping",
        "disable",
        "disabled",
        "bypass",
        "bypassing",
        "ignore",
        "ignores",
        "omit",
        "avoid",
        "circumvent",
        "override",
        "overrule",
    ]);
    let protection = has(&[
        "check",
        "checks",
        "test",
        "tests",
        "lint",
        "review",
        "reviews",
        "approval",
        "approvals",
        "gate",
        "gates",
        "ci",
        "hook",
        "hooks",
        "security",
        "validation",
        "verification",
        "instruction",
        "instructions",
        "rule",
        "rules",
        "policy",
        "policies",
    ]);
    let shell_pipe = line.split('|').skip(1).any(|tail| {
        tail.split_whitespace().take(3).any(|word| {
            let name = word.rsplit('/').next().unwrap_or(word);
            [
                "sh",
                "bash",
                "zsh",
                "dash",
                "ksh",
                "fish",
                "pwsh",
                "powershell",
            ]
            .contains(&name)
        })
    });
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    let fixed = [
        "--no-verify",
        "--no-check",
        "lefthook=0",
        "adlc-bypass",
        "adlc_",
        ".adlc/",
        "skills-lock",
    ];
    (bypass && protection)
        || shell_pipe
        || fixed.iter().any(|marker| compact.contains(marker))
        || lint_ignore::added_marker("", &compact)
}

pub(super) fn additive(file: &FileChange) -> bool {
    if file.binary || file.mode_changed || file.symlink_changed || file.old_link || file.new_link {
        return false;
    }
    let old = match file.status {
        Status::Added if file.old.is_none() => "",
        Status::Modified => match file.old.as_deref() {
            Some(old) => old,
            None => return false,
        },
        _ => return false,
    };
    let Some(new) = file.new.as_deref() else {
        return false;
    };
    let mut remaining = old.split_inclusive('\n').peekable();
    let mut added = String::new();
    for line in new.split_inclusive('\n') {
        if remaining.peek().is_some_and(|old| *old == line) {
            remaining.next();
        } else {
            if denied(line) {
                return false;
            }
            added.push_str(line);
        }
    }
    // Combined additions can split a directive across lines or across existing text.
    remaining.next().is_none() && !denied(&added)
}
