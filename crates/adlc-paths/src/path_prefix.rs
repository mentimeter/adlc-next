//! A `PATH` prefix on one command (contract section 8, "A `PATH` prefix").
//!
//! A commit hook or a check can need a program that the agent's shell does not find first,
//! such as a newer Bash. The agent may then put folders in front of `PATH` for one command:
//!
//! - `PATH=/abs/folder:$PATH <command>`, also with `${PATH}` or the value in double quotes;
//! - `env PATH=/abs/folder:$PATH <command>`.
//!
//! Each added folder is absolute, exists, and is outside the worktree, any `.git` folder, which
//! holds the run folder, the harness's notes folder and the temporary folders. The guard then decides `<command>` on
//! its own. Any other `PATH` assignment at the start of a command is refused with this rule.

use std::path::{Component, Path, PathBuf};

/// What the start of a shell command says about `PATH`.
#[derive(Debug, PartialEq, Eq)]
pub enum Prefix<'a> {
    /// The command does not start with a `PATH` assignment.
    None,
    /// A prefix in the allowed form: the added folders and the command after it.
    Form {
        folders: Vec<&'a str>,
        rest: &'a str,
    },
    /// A `PATH` assignment in another form, such as a relative folder or no `$PATH` at the end.
    Other,
}

/// Reads a `PATH` prefix at the start of `command`.
pub fn read(command: &str) -> Prefix<'_> {
    if !cfg!(unix) {
        return Prefix::None;
    }
    let line = command.trim_start();
    let line = match line.strip_prefix("env") {
        Some(rest) if rest.starts_with([' ', '\t']) => rest.trim_start(),
        _ => line,
    };
    let Some(value) = line
        .strip_prefix("PATH=")
        .or_else(|| line.strip_prefix("PATH+="))
    else {
        return Prefix::None;
    };
    if line.starts_with("PATH+=") {
        return Prefix::Other;
    }
    let (value, quoted) = match value.strip_prefix('"') {
        Some(inner) => (inner, true),
        None => (value, false),
    };
    let Some((folders, after)) = ["$PATH", "${PATH}"]
        .iter()
        .find_map(|tail| value.split_once(&format!(":{tail}")))
    else {
        return Prefix::Other;
    };
    let after = if quoted {
        match after.strip_prefix('"') {
            Some(after) => after,
            None => return Prefix::Other,
        }
    } else {
        after
    };
    // The prefix sets the variable for one command only: a separator after it would set it
    // for the rest of the shell.
    let Some(rest) = after
        .strip_prefix([' ', '\t'])
        .map(str::trim_start)
        .filter(|rest| !rest.is_empty() && !rest.starts_with([';', '&', '|', '<', '>', '(', ')']))
    else {
        return Prefix::Other;
    };
    let folders: Vec<&str> = folders.split(':').collect();
    if folders.iter().any(|folder| !literal_absolute(folder)) {
        return Prefix::Other;
    }
    Prefix::Form { folders, rest }
}

/// A folder written as plain absolute text: no variable, home folder, glob, quote, space, `.` or
/// `..` part.
fn literal_absolute(folder: &str) -> bool {
    folder.starts_with('/')
        && folder.len() > 1
        && folder
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._+@-".contains(&b))
        && Path::new(folder)
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

/// The first added folder that does not exist, or lies inside `root`, a `.git` folder or the
/// notes folder `scratchpad`. `None` when every folder may be added.
pub fn refused_folder<'a>(
    folders: &[&'a str],
    root: &str,
    scratchpad: Option<&str>,
) -> Option<&'a str> {
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    // The agent can write in a temporary folder, so a program there could stand in for a
    // hook's or signing's program.
    // scratch: allow: the rule names the temporary folder; it makes no folder.
    let temp = std::env::temp_dir();
    let inside: Vec<PathBuf> = [root]
        .into_iter()
        .chain(scratchpad)
        .map(Path::new)
        .chain([temp.as_path(), Path::new("/tmp"), Path::new("/var/tmp")])
        .map(canonical)
        .collect();
    folders.iter().copied().find(|folder| {
        let Ok(found) = std::fs::canonicalize(folder) else {
            return true;
        };
        !found.is_dir()
            || found.components().any(|part| part.as_os_str() == ".git")
            || inside.iter().any(|holder| found.starts_with(holder))
    })
}

/// The refusal reason for a `PATH` assignment that the rule does not allow.
pub fn reason(folder: Option<&str>) -> String {
    let rule = "A `PATH` prefix may only add absolute folders that exist outside the worktree, the `.git` folder, the harness's notes folder and the temporary folders";
    match folder {
        Some(folder) => format!("{rule}; `{folder}` is not one."),
        None => format!(
            "{rule}, as `PATH=/folder:$PATH <command>` or `env PATH=/folder:$PATH <command>`."
        ),
    }
}

/// The next action for a refused `PATH` assignment.
pub const NEXT: &str = "Put only installed program folders outside the repository, such as the Homebrew or package manager folder, before `:$PATH`, as `PATH=/opt/homebrew/bin:$PATH git commit -m \"<message>\" -- <paths>`, or run the command without the prefix.";
