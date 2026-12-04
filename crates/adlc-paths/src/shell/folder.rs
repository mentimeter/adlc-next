//! The folders that the commands of a shell line run in (contract 8, "The Claude Code
//! adapter"). The guard uses them to keep an agent verb in the project's repository.

use super::*;
use std::path::{Component, Path, PathBuf};

/// Shell builtins that change the shell's folder, set its variables or run code in the
/// shell itself. A later command of the line can then run in a folder, or read a
/// repository, that the reader cannot see. `cd` counts only after the leading folder
/// changes. `command` counts unless the program comes right after it.
const SHELL_STATE_BUILTINS: &[&str] = &[
    ".",
    "alias",
    "builtin",
    "cd",
    "command",
    "declare",
    "dirs",
    "enable",
    "eval",
    "exec",
    "export",
    "getopts",
    "hash",
    "let",
    "local",
    "mapfile",
    "popd",
    "pushd",
    "read",
    "readarray",
    "readonly",
    "set",
    "shopt",
    "source",
    "trap",
    "typeset",
    "unalias",
    "unset",
];

/// Shell keywords. A keyword can run a command only on a condition, or in a loop or a
/// function, so the reader does not follow it.
const SHELL_KEYWORDS: &[&str] = &[
    "!", "[[", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function",
    "if", "select", "then", "time", "until", "while",
];

/// The folders that the commands of `command` may run in, when the shell starts in
/// `workdir`. `is_program` says whether a word names the program whose folder matters.
///
/// The folders are `workdir` and each folder of a leading `cd`. Leading `cd` commands
/// come first in the line, each with one literal absolute or dot-relative folder, such as
/// `/repo`, `./sub` or `..`. A folder without a leading dot can come from `CDPATH`. When
/// every later separator is `&&` or `|`, a failed `cd` runs nothing more, so the old
/// folder drops out. Folders are read as the shell reads them by default: `..` removes
/// the folder name before it.
///
/// The error says why the folder cannot be proven: the line has an expansion, a
/// subshell, a group, a background job, an assignment or a shell keyword, a later
/// command is a builtin of [`SHELL_STATE_BUILTINS`] or `printf -v`, or a command names the
/// program but does not run it as its first word, or right after `command`. Another
/// program, such as `env -C` or `sh -c`, can choose its own folder.
pub fn line_folders(
    command: &str,
    workdir: &Path,
    is_program: impl Fn(&str) -> bool,
) -> Result<Vec<PathBuf>, String> {
    if command.contains(['\0', '\r', '`']) {
        return Err("the line has a backtick or a control character".into());
    }
    let commands = tokenise(command)
        .and_then(split_commands)
        .map_err(|why| format!("the guard cannot read the line ({why})"))?;
    let mut folders = vec![workdir.to_path_buf()];
    let mut leading = true;
    for (at, cmd) in commands.iter().enumerate() {
        if cmd.after == Some(Sep::Background) {
            return Err("the line has a background job".into());
        }
        let words = &cmd.words;
        if words.iter().any(|word| word.assignment) {
            return Err("the line sets a variable, which can name another repository".into());
        }
        if words
            .iter()
            .any(|word| word.plain && matches!(word.text.as_str(), "{" | "}"))
        {
            return Err("the line has a group of commands".into());
        }
        let Some(first) = words.first() else {
            continue;
        };
        let program = first
            .literal()
            .map_err(|_| format!("the program name `{}` is expanded by the shell", first.text))?;
        if SHELL_KEYWORDS.contains(&program) {
            return Err(format!("the line has the shell keyword `{program}`"));
        }
        if leading && program == "cd" && cmd.before != Some(Sep::Pipe) {
            let target = cd_target(&words[1..])?;
            let rest_and = commands[at..]
                .iter()
                .all(|later| matches!(later.after, None | Some(Sep::And | Sep::Pipe)));
            let joined: Vec<PathBuf> = folders.iter().map(|from| join(from, target)).collect();
            if rest_and {
                folders = joined;
            } else {
                folders.extend(joined);
            }
            continue;
        }
        leading = false;
        let direct = runs_program(words, &is_program)
            || (program == "command" && runs_program(command_operands(&words[1..]), &is_program));
        let sets_variable =
            program == "printf" && words.iter().any(|word| word.text.starts_with("-v"));
        if (SHELL_STATE_BUILTINS.contains(&program) && !direct) || sets_variable {
            return Err(format!(
                "`{program}` after the leading folder changes can change the folder, a variable or the code that runs"
            ));
        }
        if !direct
            && words
                .iter()
                .any(|word| names_program(&word.text, &is_program))
        {
            return Err(
                "the program runs through another program, which can choose its own folder".into(),
            );
        }
    }
    folders.dedup();
    Ok(folders)
}

/// The folder of a leading `cd`: one literal word, optionally after `--`, that is
/// absolute or starts with `.`.
fn cd_target(args: &[Word]) -> Result<&str, String> {
    let args = match args {
        [dash, rest @ ..] if dash.plain && dash.text == "--" => rest,
        _ => args,
    };
    let [word] = args else {
        return Err("a `cd` without exactly one folder".into());
    };
    let text = word
        .literal()
        .map_err(|_| format!("the `cd` folder `{}` is expanded by the shell", word.text))?;
    if word.ansi_escape || text.is_empty() || text.starts_with('-') {
        return Err(format!("the `cd` folder `{text}` is not a plain folder"));
    }
    if !(Path::new(text).has_root() || text.starts_with('.')) {
        return Err(format!(
            "the `cd` folder `{text}` can come from `CDPATH`; write it as `./{text}` or as an absolute path"
        ));
    }
    Ok(text)
}

/// The operands of `command`, after an optional `-p`.
fn command_operands(args: &[Word]) -> &[Word] {
    match args {
        [flag, rest @ ..] if flag.plain && flag.text == "-p" => rest,
        _ => args,
    }
}

/// Whether the first of `words` is the program: a literal word whose last path part
/// names it.
fn runs_program(words: &[Word], is_program: &impl Fn(&str) -> bool) -> bool {
    words.first().is_some_and(|word| {
        word.literal().is_ok()
            && word
                .text
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|name| is_program(&name.to_ascii_lowercase()))
    })
}

/// Whether a part of `text` names the program. Parts end at each character that is not
/// a letter, a digit, `_`, `-` or `.`.
fn names_program(text: &str, is_program: &impl Fn(&str) -> bool) -> bool {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'))
        .any(is_program)
}

/// `to` read from `from` as the shell's `cd` reads it by default: `..` removes the
/// folder name before it, and `.` stays.
fn join(from: &Path, to: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in from.join(to).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::line_folders;
    use std::path::{Path, PathBuf};

    fn program(word: &str) -> bool {
        word.rsplit('/').next() == Some("adlc-next")
    }

    fn folders(command: &str) -> Result<Vec<PathBuf>, String> {
        line_folders(command, Path::new("/work/project/sub"), program)
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_line_without_a_folder_change_runs_in_the_workdir() {
        for command in [
            "adlc-next start 'Add a note'",
            "adlc-next status | head -n 5",
            "adlc-next status | less",
            "date && adlc-next done | head",
            "git status; adlc-next next",
            "command adlc-next start x",
            "command -p adlc-next start x",
            "/opt/bin/adlc-next status",
            "ls -la",
        ] {
            assert_eq!(
                folders(command),
                Ok(paths(&["/work/project/sub"])),
                "{command}"
            );
        }
    }

    #[test]
    fn leading_folder_changes_are_read() {
        for (command, expected) in [
            ("cd /other && adlc-next start x", &["/other"][..]),
            ("cd .. && adlc-next status", &["/work/project"]),
            ("cd ../../other && adlc-next status", &["/work/other"]),
            (
                "cd -- ./a && cd ./b && adlc-next next",
                &["/work/project/sub/a/b"],
            ),
            ("cd /other && adlc-next status | head", &["/other"]),
            ("cd /../.. && adlc-next status", &["/"]),
            (
                "cd /other; adlc-next start x",
                &["/work/project/sub", "/other"],
            ),
            (
                "cd /other && adlc-next status || true",
                &["/work/project/sub", "/other"],
            ),
        ] {
            assert_eq!(folders(command), Ok(paths(expected)), "{command}");
        }
    }

    #[test]
    fn an_unreadable_folder_is_an_error() {
        for command in [
            "(cd /other && adlc-next start x)",
            "{ cd /other; adlc-next start x; }",
            "$(cd /other && adlc-next start x)",
            "echo `cd /other`; adlc-next start x",
            "ls && cd /other && adlc-next start x",
            "ls; pushd /other && adlc-next start x",
            "cd other && adlc-next start x",
            "cd && adlc-next start x",
            "cd ~/other && adlc-next start x",
            "cd $HOME && adlc-next start x",
            "cd - && adlc-next start x",
            "cd /a /b && adlc-next start x",
            "env -C /other adlc-next start x",
            "sh -c 'cd /other && adlc-next start x'",
            "xargs adlc-next start < list",
            "find /other -execdir adlc-next start x ';'",
            "exec adlc-next start x",
            "command cd /other && adlc-next start x",
            "source ./setup.sh && adlc-next start x",
            "eval 'cd /other' && adlc-next start x",
            "GIT_DIR=/other/.git adlc-next start x",
            "export GIT_DIR=/other/.git && adlc-next start x",
            "adlc-next start x &",
            "git commit -m 'adlc-next start'",
        ] {
            assert!(
                folders(command).is_err(),
                "{command}: {:?}",
                folders(command)
            );
        }
    }
}
