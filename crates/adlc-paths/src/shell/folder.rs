//! The folders that the commands of a shell line run in (contract 8, "The Claude Code
//! adapter"). The guard uses them to keep an agent verb in the project's repository.

use super::*;
use std::path::{Component, Path, PathBuf};

/// Words that change the shell's folder when they run as a command. `autocd` makes a
/// shell run `cd` for a bare folder name.
const FOLDER_WORDS: &[&str] = &["autocd", "cd", "chdir", "popd", "pushd"];

/// Long options with which a program picks the folder that it, or a program it runs,
/// works in. A word counts when it is the option or starts with the option and `=`.
const FOLDER_OPTIONS: &[&str] = &[
    "--chdir",
    "--cwd",
    "--dir",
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

/// Programs that run an argument as code or as a command line: shells, interpreters with
/// a code option, `awk`, command runners, and session or job starters. `eval`, `source`
/// and `.` run code in the shell itself. `find` runs `-exec`, and `cmake -E chdir` runs a
/// command in another folder.
const CODE_RUNNERS: &[&str] = &[
    ".",
    "alias",
    "ash",
    "awk",
    "bash",
    "bun",
    "busybox",
    "chroot",
    "cmake",
    "csh",
    "dash",
    "deno",
    "doas",
    "eval",
    "expect",
    "find",
    "fish",
    "flock",
    "gawk",
    "ksh",
    "lua",
    "mawk",
    "mksh",
    "nawk",
    "node",
    "nodejs",
    "nsenter",
    "osascript",
    "parallel",
    "perl",
    "php",
    "powershell",
    "pwsh",
    "pypy",
    "pypy3",
    "python",
    "python2",
    "python3",
    "rscript",
    "ruby",
    "runuser",
    "screen",
    "script",
    "setsid",
    "sh",
    "source",
    "ssh",
    "su",
    "sudo",
    "tclsh",
    "tcsh",
    "tmux",
    "unshare",
    "watch",
    "xargs",
    "zsh",
];

/// `git` words that run a command: an inline config such as an alias, `submodule
/// foreach`, `bisect run`, `rebase --exec` and `filter-branch`.
const GIT_RUNNER_WORDS: &[&str] = &[
    "--exec",
    "-c",
    "-x",
    "exec",
    "filter-branch",
    "foreach",
    "run",
];

/// Wrappers that run the next word as the program in the same folder, after their own
/// options, numbers and assignments.
const WRAPPERS: &[&str] = &[
    "builtin", "chrt", "command", "env", "exec", "ionice", "nice", "nohup", "npx", "stdbuf",
    "taskset", "time", "timeout",
];

/// Shell keywords that run the next word as a command.
const KEYWORDS: &[&str] = &[
    "!", "{", "do", "elif", "else", "if", "then", "until", "while",
];

/// Programs that read `-C` as a count of context lines or columns, not a folder.
const CONTEXT_PROGRAMS: &[&str] = &[
    "ag", "ack", "cat", "cut", "diff", "echo", "egrep", "fgrep", "gh", "grep", "head", "jq",
    "less", "ls", "more", "printf", "rg", "sort", "tail", "uniq", "wc",
];

/// Builtins that set a variable named in their words.
const VARIABLE_SETTERS: &[&str] = &[
    "declare",
    "export",
    "local",
    "mapfile",
    "printf",
    "read",
    "readarray",
    "readonly",
    "typeset",
];

/// The folders that the commands of `command` may run in, when the shell starts in
/// `workdir`. `names_verb` says whether a part of a word names the agent program or an
/// agent verb, or could be formed into one.
///
/// The folders are `workdir` and each folder of a leading `cd`. Leading `cd` commands
/// come first in the line, each with one literal folder. A relative folder starts at the
/// folder before it. When every later separator is `&&` or `|`, a failed `cd` runs
/// nothing more, so the old folder drops out. Folders are read as the shell reads them by
/// default: `..` removes the folder name before it.
///
/// After the leading `cd` commands, no command may change the folder. The error says why
/// the folder cannot be proven:
/// - the reader cannot read the line, such as a substitution, a backtick or parentheses;
/// - a command runs `cd`, `chdir`, `pushd` or `popd`, also behind a wrapper of
///   [`WRAPPERS`] or a keyword of [`KEYWORDS`], or a word is `autocd` ([`FOLDER_WORDS`]);
/// - outside [`CONTEXT_PROGRAMS`], a word is a folder option, or an expanded word could
///   be one: a short option with `C`, such as `env -C` or `git -C`, a long option of
///   [`FOLDER_OPTIONS`], or a `find` action of [`FOLDER_ACTIONS`];
/// - a command sets a variable of [`FOLDER_VARIABLES`];
/// - the program name has an expansion, a glob or braces that could form a folder word
///   or a code runner ([`could_form`]);
/// - a command is a code runner ([`CODE_RUNNERS`], or `git` with a word of
///   [`GIT_RUNNER_WORDS`]), and the code it runs names the program or a verb, or could
///   change the folder by the rules above. The reader splits that code into parts at
///   blanks, shell operators and `=`, with quotes, backslashes and line joins removed.
///
/// The words of any other program are data. So `cd` or `-C` inside a commit message, a
/// pull request title or a search pattern is plain text.
pub fn line_folders(
    command: &str,
    workdir: &Path,
    names_verb: impl Fn(&str) -> bool,
) -> Result<Vec<PathBuf>, String> {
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
        if let Some(why) = command_folder_change(words, &names_verb) {
            return Err(why);
        }
    }
    folders.dedup();
    Ok(folders)
}

/// Why the command of `words` can change the folder of the line. `None` when it cannot.
fn command_folder_change(words: &[Word], names_verb: &impl Fn(&str) -> bool) -> Option<String> {
    let texts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    // A variable of the command or of a setter builtin.
    let setter = program_at(words)
        .is_some_and(|at| VARIABLE_SETTERS.contains(&base_name(&words[at].text).as_str()));
    for word in words {
        let name = word.text.split('=').next().unwrap_or_default();
        if FOLDER_VARIABLES.contains(&name) && (word.assignment || setter) {
            return Some(format!("`{name}` can change the folder or the repository"));
        }
        if word.text == "autocd" {
            return Some("`autocd` makes the shell change the folder".into());
        }
    }
    let at = program_at(words)?;
    let program = &words[at];
    let name = base_name(&program.text);
    if FOLDER_WORDS.contains(&name.as_str()) {
        return Some(format!("`{name}` changes the folder"));
    }
    if expanded(program)
        && FOLDER_WORDS
            .iter()
            .chain(CODE_RUNNERS)
            .chain(WRAPPERS)
            .any(|word| could_form(&program.text, word))
    {
        return Some(format!(
            "the program name `{}` is expanded by the shell and could change the folder",
            program.text
        ));
    }
    let args = &texts[at + 1..];
    if !CONTEXT_PROGRAMS.contains(&name.as_str()) {
        if let Some(option) = texts.iter().find(|text| folder_option(text)) {
            return Some(format!("`{option}` can change the folder"));
        }
        // An expanded word could be a folder option.
        if let Some(word) = words.iter().find(|word| {
            expanded(word)
                && FOLDER_OPTIONS
                    .iter()
                    .chain(FOLDER_ACTIONS)
                    .chain(&["-C"])
                    .any(|option| could_form(&word.text, option))
        }) {
            return Some(format!(
                "`{}` is expanded by the shell and could be a folder option",
                word.text
            ));
        }
    }
    let runner = CODE_RUNNERS.contains(&name.as_str())
        || (name == "git" && args.iter().any(|text| GIT_RUNNER_WORDS.contains(text)))
        || args.iter().any(|text| text.starts_with("alias."));
    if !runner {
        return None;
    }
    for text in args {
        for part in code_parts(text) {
            if names_verb(&part) {
                return Some(format!(
                    "`{name}` runs code that names `{part}`, and that code can choose its own folder"
                ));
            }
            if let Some(why) = part_folder_change(&part) {
                return Some(why);
            }
        }
    }
    None
}

/// The index of the program of `words`: the first word that is not an assignment, after
/// the wrappers of [`WRAPPERS`] and their options, numbers and assignments.
fn program_at(words: &[Word]) -> Option<usize> {
    let mut at = words.iter().position(|word| !word.assignment)?;
    loop {
        let name = base_name(&words[at].text);
        if KEYWORDS.contains(&name.as_str()) {
            at += 1;
            words.get(at)?;
            continue;
        }
        if !WRAPPERS.contains(&name.as_str()) {
            break;
        }
        at += 1;
        while words.get(at).is_some_and(|word| {
            word.assignment
                || word.text.starts_with('-')
                || word.text.contains('=')
                || word
                    .text
                    .strip_suffix(['s', 'm', 'h', 'd'])
                    .map_or(duration(&word.text), duration)
        }) {
            at += 1;
        }
        words.get(at)?;
    }
    Some(at)
}

/// Whether `text` is a number such as `60` or `1.5`, as `timeout` and `nice` take.
fn duration(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

/// Why one part of code that another program runs can change the folder.
fn part_folder_change(part: &str) -> Option<String> {
    if FOLDER_WORDS.contains(&part) || folder_option(part) {
        return Some(format!("`{part}` can change the folder"));
    }
    if FOLDER_VARIABLES.contains(&part) {
        return Some(format!("`{part}` can change the folder or the repository"));
    }
    if part.contains(['$', '*', '?', '[', '{'])
        && FOLDER_WORDS
            .iter()
            .chain(FOLDER_ACTIONS)
            .chain(FOLDER_OPTIONS)
            .chain(FOLDER_VARIABLES)
            .chain(&["-C"])
            .any(|word| could_form(part, word))
    {
        return Some(format!(
            "`{part}` is expanded by the shell and could change the folder"
        ));
    }
    None
}

/// Whether `text` is a folder option: a short option with `C`, a long option of
/// [`FOLDER_OPTIONS`] alone or with `=`, or a `find` action of [`FOLDER_ACTIONS`].
fn folder_option(text: &str) -> bool {
    FOLDER_ACTIONS.contains(&text)
        || text
            .strip_prefix('-')
            .is_some_and(|flags| !flags.starts_with('-') && flags.contains('C'))
        || FOLDER_OPTIONS.iter().any(|option| {
            text.strip_prefix(option)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
        })
}

/// Whether the shell expands part of `word`: a variable, a glob or braces.
fn expanded(word: &Word) -> bool {
    word.dollar || word.glob
}

/// The last path part of a program word, in lower case and without a Windows program
/// extension.
fn base_name(text: &str) -> String {
    let name = text
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(text)
        .to_ascii_lowercase();
    match name.rsplit_once('.') {
        Some((stem, "exe" | "cmd" | "bat" | "com")) if !stem.is_empty() => stem.to_string(),
        _ => name,
    }
}

/// The parts of `text` that a shell would read as words if another program ran `text`
/// as code: split at blanks, shell operators and `=`, with line joins (a backslash before
/// a line break), quotes and backslashes removed.
pub fn code_parts(text: &str) -> Vec<String> {
    text.replace("\\\n", "")
        .split(|c: char| {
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
                // `$?`, `$#`, `$$`, `$!` and `$-` expand to digits or option letters, which
                // form no word here. They stay as a character that matches nothing.
                Some('?' | '#' | '$' | '!' | '-') => {
                    chars.next();
                    fragments.last_mut().expect("one fragment").push('\0');
                    continue;
                }
                _ => {
                    while chars
                        .peek()
                        .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_')
                    {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some('@' | '*')) {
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

    fn names_verb(part: &str) -> bool {
        part.rsplit('/').next() == Some("adlc-next")
            || ["start", "next", "done", "status"].contains(&part)
    }

    fn folders(command: &str) -> Result<Vec<PathBuf>, String> {
        line_folders(command, Path::new("/work/project/sub"), names_verb)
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
            "git commit -m 'cd into the folder, then run git -C there' -- a.md && adlc-next done",
            "gh pr create --title 'cd and -C in a title' --body 'adlc-next start' && adlc-next next",
            "echo 'cd /other && adlc-next start' > notes.txt && adlc-next next",
            "rg -n -C 3 'cd /other' docs && adlc-next status",
            "grep -rn 'chdir' src | head; adlc-next status",
            "echo $? && adlc-next status",
            "test $# -eq 0 && adlc-next status",
            "echo $$ > pid.txt && adlc-next status",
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
            "chdir /other && adlc-next start x",
            "sh -c 'c\\\nd /other; adlc-next start x'",
            "sh -c 'adlc-ne\\\nxt start x'",
            "bash -O autocd -c '/other; adlc-next start x'",
            "shopt -s autocd; /other; adlc-next start x",
            "python3 -c 'import os; os.system(\"adlc-next start x\")'",
            "perl -e 'system q(adlc-next start x)'",
            "node -e 'require(\"child_process\").execSync(\"adlc-next start x\")'",
            "ruby -e 'system %q(adlc-next start x)'",
            "awk 'BEGIN { system(\"adlc-next start x\") }'",
            "echo start | xargs adlc-next",
            "tmux new-session -d 'adlc-next start x'",
            "screen -dm adlc-next start x",
            "nohup sh -c 'adlc-next start x' &",
            "sudo -u me adlc-next start x",
            "git submodule foreach 'adlc-next start x'",
            "git -c alias.go='!adlc-next start x' go",
            "git config alias.go '!adlc-next start x'",
            "cmake -E chdir /other adlc-next start x",
            "pnpm --dir /other exec adlc-next start x",
            "npm -C /other exec adlc-next start x",
            "git $opt /other status && adlc-next start x",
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
