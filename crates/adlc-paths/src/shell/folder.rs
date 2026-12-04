//! The folders that the commands of a shell line run in (contract 8, "The Claude Code
//! adapter"). The guard uses them to keep an agent verb in the project's repository.

use super::*;
use std::path::{Component, Path, PathBuf};

/// Words that change the shell's folder.
const FOLDER_WORDS: &[&str] = &["cd", "pushd", "popd"];

/// Long options with which a program picks the folder that it, or a program it runs,
/// works in. A word counts when it is the option or starts with the option and `=`.
const FOLDER_OPTIONS: &[&str] = &[
    "--chdir",
    "--cwd",
    "--directory",
    "--git-dir",
    "--prefix",
    "--work-tree",
    "--workdir",
];

/// `find` actions that run a program in the folder of each match.
const FOLDER_ACTIONS: &[&str] = &["-execdir", "-okdir"];

/// Variables that pick the folder or the repository that Git and the shell use.
const FOLDER_VARIABLES: &[&str] = &[
    "CDPATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CEILING_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_DIR",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_WORK_TREE",
    "OLDPWD",
    "PWD",
];

/// The folders that the commands of `command` may run in, when the shell starts in
/// `workdir`.
///
/// The folders are `workdir` and each folder of a leading `cd`. Leading `cd` commands
/// come first in the line, each with one literal folder. A relative folder starts at the
/// folder before it. When every later separator is `&&` or `|`, a failed `cd` runs
/// nothing more, so the old folder drops out. Folders are read as the shell reads them by
/// default: `..` removes the folder name before it.
///
/// After the leading `cd` commands, no part of the line may change the folder. The reader
/// looks into every word, quoted text included, because another program can run a quoted
/// word as code. The error says why the folder cannot be proven:
/// - the reader cannot read the line, such as a substitution, a backtick or parentheses;
/// - a part of a word is `cd`, `pushd` or `popd` ([`FOLDER_WORDS`]);
/// - a part is a folder option: a short option with `C`, such as `env -C` or `git -C`, a
///   long option of [`FOLDER_OPTIONS`], or a `find` action of [`FOLDER_ACTIONS`];
/// - a part names a variable of [`FOLDER_VARIABLES`];
/// - a part has an expansion, a glob or braces that could form one of these words
///   ([`could_form`]).
pub fn line_folders(command: &str, workdir: &Path) -> Result<Vec<PathBuf>, String> {
    if command.contains(['\0', '\r']) {
        return Err("the line has a control character".into());
    }
    let commands = tokenise(command)
        .and_then(split_commands)
        .map_err(|why| format!("the guard cannot read the line ({why})"))?;
    let mut folders = vec![workdir.to_path_buf()];
    let mut leading = true;
    for (at, cmd) in commands.iter().enumerate() {
        let words = &cmd.words;
        if leading
            && cmd.before != Some(Sep::Pipe)
            && words
                .first()
                .is_some_and(|word| word.plain && word.text == "cd")
        {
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
        for text in words
            .iter()
            .chain(cmd.redirects.iter().map(|(_, word)| word))
            .map(|word| word.text.as_str())
        {
            if let Some(why) = folder_change(text) {
                return Err(why);
            }
        }
    }
    folders.dedup();
    Ok(folders)
}

/// Why `text`, read as a word or as code that another program runs, can change the
/// folder. `None` when it cannot.
fn folder_change(text: &str) -> Option<String> {
    for part in code_parts(text) {
        let dynamic = part.contains(['$', '*', '?', '[', '{']);
        if FOLDER_WORDS.contains(&part.as_str())
            || FOLDER_ACTIONS.contains(&part.as_str())
            || short_folder_option(&part)
            || FOLDER_OPTIONS.iter().any(|option| {
                part.strip_prefix(option)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
            })
        {
            return Some(format!("`{part}` can change the folder"));
        }
        if let Some(name) = FOLDER_VARIABLES.iter().find(|name| {
            part.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|word| word == **name)
        }) {
            return Some(format!("`{name}` can change the folder or the repository"));
        }
        if dynamic
            && FOLDER_WORDS
                .iter()
                .chain(FOLDER_ACTIONS)
                .chain(FOLDER_OPTIONS)
                .chain(FOLDER_VARIABLES)
                .chain(&["-C"])
                .any(|word| could_form(&part, word))
        {
            return Some(format!(
                "`{part}` is expanded by the shell and could change the folder"
            ));
        }
    }
    None
}

/// A short option word with `C`, such as `-C` or `-iC`: `env`, `git`, `make` and `tar`
/// read it as a folder.
fn short_folder_option(part: &str) -> bool {
    part.strip_prefix('-')
        .is_some_and(|flags| !flags.starts_with('-') && flags.contains('C'))
}

/// The parts of `text` that a shell would read as words if another program ran `text`
/// as code: split at blanks, shell operators and `=`, with quotes and backslashes
/// removed.
fn code_parts(text: &str) -> Vec<String> {
    text.split(|c: char| {
        c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>' | '`' | '=')
    })
    .map(|part| {
        part.chars()
            .filter(|c| !matches!(c, '\'' | '"' | '\\'))
            .collect::<String>()
    })
    .filter(|part| !part.is_empty())
    .collect()
}

/// Whether the shell could expand `pattern` to `target`. An expansion (`$NAME`,
/// `${…}`, `$(…)`), a glob (`*`, `?`, `[…]`) and braces with a `,` or `..` can each
/// stand for any text. The literal text between them must appear in `target` in order, anchored at
/// the start and the end when the pattern starts or ends with it. Case is ignored. A
/// pattern without such a form can only be itself, so it is not checked here.
pub fn could_form(pattern: &str, target: &str) -> bool {
    let pattern = pattern.to_ascii_lowercase();
    let target = target.to_ascii_lowercase();
    let mut fragments: Vec<String> = vec![String::new()];
    let mut wild = false;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        let close = match c {
            '$' => match chars.peek() {
                Some('{') => Some('}'),
                Some('(') => Some(')'),
                _ => {
                    while chars
                        .peek()
                        .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_')
                    {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some('@' | '*' | '#' | '?' | '!' | '-')) {
                        chars.next();
                    }
                    None
                }
            },
            '[' => Some(']'),
            // Braces expand only with a `,` or `..` inside, so `{}` stays as it is.
            '{' if brace_expansion(chars.clone()) => Some('}'),
            '*' | '?' => None,
            literal => {
                fragments.last_mut().expect("one fragment").push(literal);
                continue;
            }
        };
        if let Some(close) = close {
            for inside in chars.by_ref() {
                if inside == close {
                    break;
                }
            }
        }
        wild = true;
        fragments.push(String::new());
    }
    if !wild {
        return false;
    }
    let (first, rest) = fragments.split_first().expect("one fragment");
    let Some(mut left) = target.strip_prefix(first.as_str()) else {
        return false;
    };
    let Some((last, middle)) = rest.split_last() else {
        return true;
    };
    for fragment in middle {
        match left.find(fragment.as_str()) {
            Some(at) => left = &left[at + fragment.len()..],
            None => return false,
        }
    }
    left.ends_with(last.as_str())
}

/// Whether the text after a `{` holds a `,` or `..` before its `}`.
fn brace_expansion(chars: impl Iterator<Item = char>) -> bool {
    let inside: String = chars.take_while(|c| *c != '}').collect();
    inside.contains(',') || inside.contains("..")
}

/// The folder of a leading `cd`: one literal word, optionally after `--`.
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
    Ok(text)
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
    use super::{could_form, line_folders};
    use std::path::{Path, PathBuf};

    fn folders(command: &str) -> Result<Vec<PathBuf>, String> {
        line_folders(command, Path::new("/work/project/sub"))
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
            "/opt/bin/adlc-next status",
            "adlc-next start x &",
            "ls -la",
            "git commit -m 'docs: explain adlc-next start' -- docs/a.md",
            "gh pr create --title 'fix: adlc-next next reads the step' --body 'See adlc-next status.'",
            "echo 'run adlc-next start first' > notes.txt",
            "rg -n 'adlc-next (start|next)' docs/*.md",
            "timeout 60 adlc-next status",
            "npx adlc-next status",
            "nohup adlc-next status",
            "time adlc-next status",
            "ADLC_NEXT_HARNESS=claude-code adlc-next status",
            "cargo clippy -- -D warnings && adlc-next done",
            "cat \"$HOME/notes.md\" && adlc-next next",
            "find . -name '*.md' -exec cat {} ';' && adlc-next next",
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
            ("cd inner && adlc-next status", &["/work/project/sub/inner"]),
            ("cd ../../other && adlc-next status", &["/work/other"]),
            (
                "cd -- ./a && cd b && adlc-next next",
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
            "if cd /other; then adlc-next start x; fi",
            "! cd /other; adlc-next start x",
            "cd && adlc-next start x",
            "cd ~/other && adlc-next start x",
            "cd $HOME && adlc-next start x",
            "cd - && adlc-next start x",
            "cd /a /b && adlc-next start x",
            "env -C /other adlc-next start x",
            "env -iC /other adlc-next start x",
            "env --chdir=/other adlc-next start x",
            "git -C /other status && adlc-next start x",
            "make -C /other start",
            "sh -c 'cd /other && adlc-next start x'",
            "bash -c \"c''d /other; adlc-next start x\"",
            "sh -c 'c\\d /other; adlc-next start x'",
            "find /other -execdir adlc-next start x ';'",
            "command cd /other && adlc-next start x",
            "builtin cd /other && adlc-next start x",
            "eval 'cd /other' && adlc-next start x",
            "alias go=cd; go /other; adlc-next start x",
            "GIT_DIR=/other/.git adlc-next start x",
            "export GIT_WORK_TREE=/other && adlc-next start x",
            "CDPATH=/other adlc-next start x",
            "x=c; $x$x /other; adlc-next start x",
            "${GO} /other && adlc-next start x",
            "[c]d /other; adlc-next start x",
            "{c,x}d /other; adlc-next start x",
            "sh -c '$0 /other; adlc-next start x' cd",
            "npx --prefix /other adlc-next start x",
        ] {
            assert!(
                folders(command).is_err(),
                "{command}: {:?}",
                folders(command)
            );
        }
    }

    #[test]
    fn an_expansion_could_form_a_word_when_its_literal_text_fits() {
        for (pattern, target) in [
            ("$x", "cd"),
            ("${a}-next", "adlc-next"),
            ("adlc-$y", "adlc-next"),
            ("adl?-next", "adlc-next"),
            ("{adlc,x}-next", "adlc-next"),
            ("[a]dlc-next", "adlc-next"),
            ("st$x", "start"),
            ("$a$b", "-C"),
        ] {
            assert!(could_form(pattern, target), "{pattern} {target}");
        }
        for (pattern, target) in [
            ("$HOME/notes.md", "cd"),
            ("docs/*.md", "cd"),
            ("adlc-next", "adlc-next"),
            ("{}", "cd"),
            ("{x}d", "cd"),
            ("x$y", "cd"),
            ("$y-old", "adlc-next"),
        ] {
            assert!(!could_form(pattern, target), "{pattern} {target}");
        }
    }
}
