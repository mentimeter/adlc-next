//! Prove that added CODEOWNERS lines cover only paths absent from the base.
use super::*;

/// A path mention alone is not a request to change the ownership file. A reference after
/// `owner:` that names CODEOWNERS is not one either.
pub(super) fn request_change(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if let Some((before, reference)) = lower.split_once("owner:")
        && !before.contains("codeowners")
        && reference.contains("codeowners")
    {
        return false;
    }
    change_word(text)
}

/// Whether `text` holds a change word outside link targets and URLs (contract §5, "Rules for the
/// request scan"). A link names a place, so the words of its target are not an action.
pub(super) fn change_word(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        outside_links(word)
            .split(|c: char| !c.is_alphabetic())
            .any(is_change_word)
    })
}

fn is_change_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "add"
            | "adds"
            | "adding"
            | "change"
            | "changes"
            | "changing"
            | "create"
            | "creates"
            | "creating"
            | "delete"
            | "deletes"
            | "deleting"
            | "edit"
            | "edits"
            | "editing"
            | "modify"
            | "modifies"
            | "modifying"
            | "remove"
            | "removes"
            | "removing"
            | "replace"
            | "replaces"
            | "replacing"
            | "update"
            | "updates"
            | "updating"
            | "fix"
            | "fixes"
            | "fixing"
            | "adjust"
            | "adjusts"
            | "adjusting"
            | "alter"
            | "alters"
            | "altering"
            | "amend"
            | "amends"
            | "amending"
            | "append"
            | "appends"
            | "appending"
            | "move"
            | "moves"
            | "moving"
            | "rename"
            | "renames"
            | "renaming"
            | "rewrite"
            | "rewrites"
            | "rewriting"
            | "revise"
            | "revises"
            | "revising"
    )
}

/// The parts of a whitespace word outside a Markdown link target and a URL.
fn outside_links(word: &str) -> String {
    let mut pieces = word.split("](");
    let mut kept = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        kept.push(' ');
        kept.push_str(piece.split_once(')').map_or("", |(_, after)| after));
    }
    if let Some(at) = kept.find("://") {
        let scheme = kept[..at]
            .char_indices()
            .rev()
            .find(|&(_, c)| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
            .map_or(0, |(i, c)| i + c.len_utf8());
        kept.truncate(scheme);
    }
    kept
}

/// Unknown content, pattern syntax or base paths keep the ownership signal.
pub(super) fn only_new_paths(diff: &Diff, file: &FileChange) -> bool {
    let Some(base) = diff.base_paths.as_ref() else {
        return false;
    };
    if file.binary || file.mode_changed || file.symlink_changed || file.old_link || file.new_link {
        return false;
    }
    // Nested copies can have platform-specific pattern roots.
    if ![
        "CODEOWNERS",
        ".github/CODEOWNERS",
        "docs/CODEOWNERS",
        ".gitlab/CODEOWNERS",
    ]
    .contains(&file.path.as_str())
    {
        return false;
    }
    let old = match file.status {
        // A new file can supersede a base CODEOWNERS file, even when its patterns
        // only match new paths. Treat any base CODEOWNERS as a possible conflict.
        Status::Added if !base.iter().any(|path| is_codeowners(path)) => "",
        Status::Modified if base.iter().any(|path| path == &file.path) => match file.old.as_deref()
        {
            Some(old) => old,
            None => return false,
        },
        _ => return false,
    };
    let Some(new) = file.new.as_deref() else {
        return false;
    };
    // Old lines must remain in order, with their exact line endings.
    let mut before = old.split_inclusive('\n').peekable();
    let mut patterns = Vec::new();
    for line in new.split_inclusive('\n') {
        if before.peek().is_some_and(|old| *old == line) {
            before.next();
            continue;
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let Some(pattern) = words.next() else {
            return false;
        };
        let owners: Vec<_> = words.collect();
        if owners.is_empty()
            || owners
                .iter()
                .any(|owner| !owner.starts_with('@') && !owner.contains('@'))
            || !supported(pattern)
        {
            return false;
        }
        patterns.push(pattern);
    }
    if before.next().is_some() || patterns.is_empty() {
        return false;
    }
    patterns.into_iter().all(|pattern| {
        !base.iter().any(|path| pattern_matches(pattern, path, true))
            && diff.files.iter().any(|added| {
                added.status == Status::Added
                    && !base.iter().any(|path| path == &added.path)
                    && pattern_matches(pattern, &added.path, false)
            })
    })
}

// Accept the unambiguous subset of gitignore patterns. Other syntax fails closed.
fn supported(pattern: &str) -> bool {
    let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
    !pattern.is_empty()
        && !pattern.contains("//")
        && !pattern.contains(['?', '[', ']', '{', '}', '\\', '!', '#'])
        && pattern.trim_end_matches('/').split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && (!part.contains("**") || part == "**")
        })
}

fn pattern_matches(pattern: &str, path: &str, base: bool) -> bool {
    let anchored = pattern.starts_with('/');
    let directory = pattern.ends_with('/');
    let pattern = pattern.trim_start_matches('/').trim_end_matches('/');
    let candidate_matches = |candidate: &str| {
        if !anchored && !pattern.contains('/') {
            // A single name can match at any depth.
            candidate
                .rsplit('/')
                .next()
                .is_some_and(|name| matches(pattern, name))
        } else {
            matches(pattern, candidate)
        }
    };
    // A folder match covers the paths underneath it. For base evidence, also treat a
    // leaf as a possible folder, so an uncertain match cannot remove the signal.
    path.match_indices('/')
        .map(|(index, _)| &path[..index])
        .any(candidate_matches)
        || ((!directory || base) && candidate_matches(path))
}
