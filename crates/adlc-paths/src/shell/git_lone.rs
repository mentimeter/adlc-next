//! A git command that stands alone on its line, in a form the guard reads in full.
//!
//! [`worktree_add`](super::worktree_add) and [`git_fetch`](super::git_fetch) answer for the
//! whole line, not for one part of it. Any other line is [`Lone::Other`], and the rules of the
//! step judge it as before.

use super::*;

/// What a shell line says about one kind of lone git command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Lone<T> {
    /// The line is not exactly one such command.
    Other,
    /// One literal command in the form that the guard reads.
    Form(T),
    /// A lone command of this kind in a form that the guard does not read. The reason says why.
    Refused(String),
}

/// The words after `git` and `names`, when `command` is exactly one `git <names>` command
/// with plain words, no assignment, no separator and no redirect. `Ok(None)` when the line
/// is any other command, and `Err` when it is this command with a separator or a redirect.
pub(super) fn lone_args(command: &str, names: &[&str]) -> Result<Option<Vec<Word>>, String> {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return Ok(None);
    };
    let [one] = commands.as_slice() else {
        return Ok(None);
    };
    let [program, rest @ ..] = one.words.as_slice() else {
        return Ok(None);
    };
    if !(program.plain && program.text == "git") || rest.len() < names.len() {
        return Ok(None);
    }
    let (head, args) = rest.split_at(names.len());
    if !head
        .iter()
        .zip(names)
        .all(|(word, name)| word.plain && word.text == *name)
    {
        return Ok(None);
    }
    if one.before.is_some() || one.after.is_some() {
        return Err("it has a separator or a background job".into());
    }
    if !one.redirects.is_empty() {
        return Err("it has a redirect".into());
    }
    Ok(Some(args.to_vec()))
}

/// The text of a word that the shell takes as it is, with no escape that the guard cannot read.
pub(super) fn literal_word(word: &Word) -> Result<&str, String> {
    if word.ansi_escape || word.backslash {
        return Err("a word has an escape that the guard does not read".into());
    }
    word.literal()
}
