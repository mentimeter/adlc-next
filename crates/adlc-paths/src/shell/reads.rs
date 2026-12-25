//! Programs and forms that only read.

use super::*;

/// Programs that only read.
pub(crate) const READ_ONLY: &[&str] = &[
    "cat", "grep", "ls", "head", "tail", "wc", "echo", "printf", "pwd", "true", "test", "[",
    "diff", "cut",
];

/// Programs that only read in some forms: [`reads_only`] checks their arguments.
pub(crate) const READ_ONLY_FORMS: &[&str] = &[
    "date", "sed", "awk", "jq", "python3", "python", "node", "rg", "find", "tree",
];

/// Whether a program from [`READ_ONLY`] or [`READ_ONLY_FORMS`] only reads with these literal arguments.
pub(crate) fn reads_only(program: &str, args: &[&str]) -> bool {
    match program {
        "date" => date_reads(args),
        "sed" => sed_prints(args),
        "awk" => awk_reads(args),
        "jq" => jq_reads(args),
        "python3" | "python" => {
            json_tool(args) == Some(JsonTool::Isolated) || super::inline::python_inline_reads(args)
        }
        // `node -v` prints the version and loads no script.
        "node" => matches!(args, ["-v"] | ["--version"]) || super::inline::node_inline_reads(args),
        "rg" => rg_reads(args),
        "find" => find_reads(args),
        "tree" => tree_reads(args),
        _ => READ_ONLY.contains(&program),
    }
}

/// `rg` without an option that runs a program: `--pre`, `--pre-glob` and `--hostname-bin`.
pub(super) fn rg_reads(args: &[&str]) -> bool {
    !args
        .iter()
        .take_while(|arg| **arg != "--")
        .any(|arg| arg.starts_with("--pre") || arg.starts_with("--hostname-bin"))
}

/// The `find` actions that delete, run a program or write a file.
pub(super) const FIND_WRITING: &[&str] = &[
    "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls",
];

/// `find` without an action from [`FIND_WRITING`].
pub(super) fn find_reads(args: &[&str]) -> bool {
    !args.iter().any(|arg| FIND_WRITING.contains(arg))
}

/// `tree` without an option that names an output file: `-o`, in a cluster or alone, and
/// `--output`.
pub(super) fn tree_reads(args: &[&str]) -> bool {
    args.iter().all(|arg| match arg.strip_prefix("--") {
        Some(long) => {
            !(long.starts_with("o") && "output".starts_with(long.split('=').next().unwrap_or(long)))
        }
        None => !(arg.starts_with('-') && arg.len() > 1 && arg[1..].contains('o')),
    })
}

/// Whether `printf` may assign a shell variable: `printf -v NAME` sets a variable, such as
/// `HOME` or `CDPATH`, without `=` or `$`. A first argument that is not literal, or that
/// starts with `-` and is not `--`, may be such an option.
pub(super) fn printf_may_assign(args: &[Word]) -> bool {
    args.first().is_some_and(|first| {
        first
            .literal()
            .map_or(true, |text| text.starts_with('-') && text != "--")
    })
}

/// `jq` that only prints: a filter, input files and options from a fixed list, or
/// `jq --version` alone. `-i`, `--in-place` (an edit in place in some jq versions) and
/// every other option stay unknown. A file may not start with `-`.
pub(super) fn jq_reads(args: &[&str]) -> bool {
    args == ["--version"] || jq_operands(args).is_some_and(|operands| operands > 0)
}

/// The number of operands of a `jq` call with only read-form options: the filter and the
/// input files. `None` when an option is not a read-form option.
pub(super) fn jq_operands(args: &[&str]) -> Option<usize> {
    let number = |n: Option<&&str>| {
        n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut words = args.iter();
    let mut operands = 0;
    while let Some(&text) = words.next() {
        let known = match text {
            "--indent" => number(words.next()),
            "--arg" | "--argjson" => words.next().is_some() && words.next().is_some(),
            "--raw-output"
            | "--join-output"
            | "--compact-output"
            | "--exit-status"
            | "--slurp"
            | "--null-input"
            | "--raw-input"
            | "--sort-keys"
            | "--monochrome-output"
            | "--color-output"
            | "--ascii-output"
            | "--tab" => true,
            option if option.starts_with('-') => {
                let flags = &option[1..];
                !flags.is_empty() && flags.chars().all(|c| "rjcesnRSCMa".contains(c))
            }
            _ => {
                operands += 1;
                true
            }
        };
        if !known {
            return None;
        }
    }
    Some(operands)
}

/// `grep` that reads only standard input: one pattern, or `-e PATTERN`s, and options
/// from a short list. No file, no `-r`, no `-f` and no long option.
pub(super) fn grep_stdin(args: &[&str]) -> bool {
    let number = |n: Option<&&str>| {
        n.is_some_and(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut words = args.iter();
    let mut patterns = 0;
    let mut operands = 0;
    while let Some(&text) = words.next() {
        let known = match text {
            "-e" => {
                patterns += 1;
                words.next().is_some()
            }
            "-m" | "-A" | "-B" | "-C" => number(words.next()),
            option if option.starts_with('-') => {
                let flags = &option[1..];
                !flags.is_empty() && flags.chars().all(|c| "icvnEFwxoqsHh".contains(c))
            }
            _ => {
                operands += 1;
                true
            }
        };
        if !known {
            return false;
        }
    }
    if patterns > 0 {
        operands == 0
    } else {
        operands == 1
    }
}

/// `cargo [+TOOLCHAIN] fmt` with `--check`, alone: it compares the files with their
/// formatted form and writes none. Options come from a short list. After `--`, only
/// `--check` may follow.
pub(crate) fn cargo_fmt_check(command: &str) -> bool {
    if command.contains(['`', '\\', '\0', '\r', '$']) {
        return false;
    }
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    let [cmd] = commands.as_slice() else {
        return false;
    };
    if cmd.before.is_some()
        || cmd
            .after
            .is_some_and(|sep| !matches!(sep, Sep::Semi | Sep::Newline))
        || cmd
            .words
            .iter()
            .any(|word| word.literal().is_err() || word.assignment || word.backslash)
    {
        return false;
    }
    let words: Vec<&str> = cmd.words.iter().map(|word| word.text.as_str()).collect();
    let mut rest = match words.as_slice() {
        ["cargo", toolchain, "fmt", rest @ ..]
            if toolchain.len() > 1
                && toolchain.starts_with('+')
                && toolchain[1..]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')) =>
        {
            rest
        }
        ["cargo", "fmt", rest @ ..] => rest,
        _ => return false,
    };
    let mut check = false;
    while let Some((&word, more)) = rest.split_first() {
        rest = more;
        match word {
            "--check" => check = true,
            "--all" | "-q" | "--quiet" | "-v" | "--verbose" => {}
            "-p" | "--package" => {
                let Some((&name, more)) = rest.split_first() else {
                    return false;
                };
                if name.is_empty() || name.starts_with('-') {
                    return false;
                }
                rest = more;
            }
            "--" => {
                if !rest.iter().all(|word| *word == "--check") || rest.is_empty() {
                    return false;
                }
                check = true;
                rest = &[];
            }
            other => {
                let Some(name) = other.strip_prefix("--package=") else {
                    return false;
                };
                if name.is_empty() || name.starts_with('-') {
                    return false;
                }
            }
        }
    }
    check
}

/// How `python3 -m json.tool` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JsonTool {
    /// `-I` comes before `-m`: Python ignores the working folder and the `PYTHON*` variables.
    Isolated,
    /// Python puts the working folder first on its import path.
    Bare,
}

/// `python3 [-I] [-B] -m json.tool [options] [infile]`: the JSON formatter with at most
/// one operand. A second operand is an output file, so it is not a read form. Options come
/// from a fixed list, without abbreviations.
pub(crate) fn json_tool(args: &[&str]) -> Option<JsonTool> {
    let mut isolated = false;
    let mut at = 0;
    loop {
        match *args.get(at)? {
            "-I" => isolated = true,
            "-B" => {}
            "-m" => break,
            _ => return None,
        }
        at += 1;
    }
    if args.get(at + 1) != Some(&"json.tool") {
        return None;
    }
    let mut words = args[at + 2..].iter();
    let mut operands = 0;
    while let Some(&text) = words.next() {
        match text {
            "--indent" => {
                let width = words.next()?;
                if width.is_empty() || !width.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
            "--sort-keys" | "--no-ensure-ascii" | "--json-lines" | "--tab" | "--no-indent"
            | "--compact" => {}
            option if option.starts_with('-') => return None,
            _ => operands += 1,
        }
    }
    (operands <= 1).then_some(if isolated {
        JsonTool::Isolated
    } else {
        JsonTool::Bare
    })
}

/// A line that is exactly one `python3 -m json.tool` call without `-I`, with literal
/// words, no assignment and no redirect.
pub(crate) fn bare_json_tool(command: &str) -> bool {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    let [cmd] = commands.as_slice() else {
        return false;
    };
    let Some((program, args)) = cmd.words.split_first() else {
        return false;
    };
    cmd.redirects.is_empty()
        && !program.assignment
        && matches!(program.literal(), Ok("python3" | "python"))
        && literal_texts(args).is_some_and(|args| json_tool(&args) == Some(JsonTool::Bare))
}

/// Whether Python, started in `folder`, could import a module from it in place of a
/// standard module: a `.py`, `.pyc`, `.pyo`, `.pyw`, `.pyd` or `.so` file, or a folder
/// with any `__init__.*` file. A folder that cannot be listed counts.
pub(crate) fn python_modules_in(folder: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if [".py", ".pyc", ".pyo", ".pyw", ".pyd", ".so"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        {
            return true;
        }
        // Any `__init__.*` makes a regular package, an extension module such as
        // `__init__.abi3.so` too. A folder that cannot be listed counts.
        let path = entry.path();
        if path.is_dir() {
            let Ok(inner) = std::fs::read_dir(&path) else {
                return true;
            };
            for file in inner {
                let Ok(file) = file else {
                    return true;
                };
                if file
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("__init__.")
                {
                    return true;
                }
            }
        }
    }
    false
}

/// The parts of a list of commands joined at the top level by `&&`, `||`, `;` or newlines,
/// as text, for a guard that judges each part on its own. `None` when the line has fewer
/// than two parts, or holds anything that could carry state or text across parts: `$`,
/// backticks, `\`, parentheses, braces, a comment, a here-document or a background job.
/// Whether `command` may write through a redirect: `>`, `>>`, `>|`, `&>` and a `>&` whose
/// target is not a descriptor number. A line that the shell reader cannot read counts.
pub(crate) fn has_write_redirect(command: &str) -> bool {
    let Ok(tokens) = tokenise(command) else {
        return true;
    };
    let mut tokens = tokens.iter().peekable();
    while let Some(token) = tokens.next() {
        // A plain `/dev/null` target discards the output and writes no file.
        let discard = matches!(
            tokens.peek(),
            Some(Token::Word(word)) if word.plain && word.text == "/dev/null"
        );
        match token {
            Token::Redirect(Redirect::Write | Redirect::Duplicate) if discard => {}
            Token::Redirect(Redirect::Write) => return true,
            Token::Redirect(Redirect::Duplicate) => {
                let descriptor = matches!(
                    tokens.peek(),
                    Some(Token::Word(word)) if !word.text.is_empty()
                        && word.text.bytes().all(|b| b.is_ascii_digit())
                );
                if !descriptor {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

pub(crate) fn top_level_parts(command: &str) -> Option<Vec<String>> {
    const MAX_LIST_PARTS: usize = 32;
    if command.contains(['\0', '\r']) {
        return None;
    }
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut separators = 0;
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    let mut previous = ' ';
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                }
                part.push(c);
            }
            Some(_) => {
                if matches!(c, '$' | '`' | '\\') {
                    return None;
                }
                if c == '"' {
                    quote = None;
                }
                part.push(c);
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    part.push(c);
                }
                '$' | '`' | '\\' | '(' | ')' | '{' | '}' | '#' => return None,
                '<' if chars.peek() == Some(&'<') => return None,
                ';' if chars.peek() == Some(&';') => return None,
                ';' | '\n' => {
                    parts.push(std::mem::take(&mut part));
                    separators += 1;
                }
                '&' if chars.peek() == Some(&'&') => {
                    chars.next();
                    parts.push(std::mem::take(&mut part));
                    separators += 1;
                }
                '&' if previous == '>' || previous == '<' || chars.peek() == Some(&'>') => {
                    part.push(c);
                }
                '&' => return None,
                '|' if chars.peek() == Some(&'|') => {
                    chars.next();
                    parts.push(std::mem::take(&mut part));
                    separators += 1;
                }
                _ => part.push(c),
            },
        }
        previous = c;
    }
    if quote.is_some() {
        return None;
    }
    parts.push(part);
    let written = separators;
    // A `;` or newline may end the line. Any other empty part is not a list.
    let ended = command.trim_end_matches([' ', '\t']).ends_with([';', '\n']);
    if ended {
        while parts.last().is_some_and(|last| last.trim().is_empty()) {
            parts.pop();
        }
    }
    let parts: Vec<String> = parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .collect();
    // Each part is judged on its own, so a long list costs one decision per part.
    if parts.len() < 2 || parts.len() > MAX_LIST_PARTS || parts.iter().any(String::is_empty) {
        return None;
    }
    // The shell reader must see the same list.
    let tokens = tokenise(command).ok()?;
    let seen = tokens
        .iter()
        .filter(|token| {
            matches!(
                token,
                Token::Sep(Sep::Semi | Sep::Newline | Sep::And | Sep::Or)
            )
        })
        .count();
    let background = tokens
        .iter()
        .any(|token| matches!(token, Token::Sep(Sep::Background)));
    (seen == written && !background).then_some(parts)
}

/// `date` that only prints: a `+FORMAT` and options that choose the time or its form. A bare operand
/// and `-s`/`--set` set the clock, and every other option stays unknown.
pub(super) fn date_reads(args: &[&str]) -> bool {
    let mut words = args.iter();
    while let Some(&text) = words.next() {
        let valued = matches!(text, "-d" | "--date" | "-r" | "--reference");
        if valued {
            if words.next().is_none() {
                return false;
            }
            continue;
        }
        let iso = |spec: &str| matches!(spec, "date" | "hours" | "minutes" | "seconds" | "ns");
        let reads = text.starts_with('+')
            || matches!(
                text,
                "-u" | "--utc" | "--universal" | "-R" | "--rfc-email" | "-I" | "--iso-8601"
            )
            || text.strip_prefix("-I").is_some_and(iso)
            || text.strip_prefix("--iso-8601=").is_some_and(iso)
            || text
                .strip_prefix("--rfc-3339=")
                .is_some_and(|spec| matches!(spec, "date" | "seconds" | "ns"))
            || text.starts_with("--date=")
            || text.starts_with("--reference=");
        if !reads {
            return false;
        }
    }
    true
}

/// A part that may follow an agent verb in a command list: `date` in its read form without
/// a reference file, `echo` with literal words, `pwd` or `true`, with no assignment and no
/// redirect. It reads no file, no folder and no state of the run, so the verb's change of
/// step cannot change its decision (contract section 8, "Agent verbs in a command list").
pub(crate) fn reads_no_state(part: &str) -> bool {
    if part.contains(['`', '\\', '\0', '\r', '$']) {
        return false;
    }
    let Ok(commands) = tokenise(part).and_then(split_commands) else {
        return false;
    };
    let [cmd] = commands.as_slice() else {
        return false;
    };
    if !cmd.redirects.is_empty() || cmd.words.iter().any(|word| word.assignment) {
        return false;
    }
    let Some(words) = literal_texts(&cmd.words) else {
        return false;
    };
    match words.split_first() {
        Some((&"date", args)) => {
            date_reads(args)
                && !args.iter().any(|arg| {
                    matches!(*arg, "-r" | "--reference") || arg.starts_with("--reference=")
                })
        }
        Some((&"echo", _)) => true,
        Some((&("pwd" | "true"), [])) => true,
        _ => false,
    }
}

/// `sed -n 'LINESp' FILE…`: print a line or a range of lines. `LINES` is `N`, `$`, `N,M` or `N,$`. Every
/// other script can write or run a program (`w`, `e`, `s///w`), so it stays unknown.
pub(super) fn sed_prints(args: &[&str]) -> bool {
    let [quiet, script, files @ ..] = args else {
        return false;
    };
    let line =
        |part: &str| part == "$" || (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    let lines = script
        .strip_suffix('p')
        .is_some_and(|range| match range.split_once(',') {
            Some((from, to)) => from != "$" && line(from) && line(to),
            None => line(range),
        });
    matches!(*quiet, "-n" | "--quiet" | "--silent")
        && lines
        && files
            .iter()
            .all(|file| !file.is_empty() && !file.starts_with('-'))
}

/// `awk [-F SEP] [-v NAME=VALUE]… [--] 'PROGRAM' [FILE]…`, with a program that
/// [`awk_program_reads`] accepts. Any other option may load or write a file, such as `-f`,
/// `-i`, `-l`, `-o`, `-p` or `-d` in gawk. No file may start with `-`, except a bare `-`.
pub(super) fn awk_reads(args: &[&str]) -> bool {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        match *arg {
            "-F" => at += 2,
            "-v" if args.get(at + 1).is_some_and(|value| awk_assignment(value)) => at += 2,
            "--" => {
                at += 1;
                break;
            }
            _ if arg.len() > 2 && arg.starts_with("-F") => at += 1,
            _ if arg.strip_prefix("-v").is_some_and(awk_assignment) => at += 1,
            _ if arg.starts_with('-') => return false,
            _ => break,
        }
    }
    let Some((program, files)) = args.get(at..).and_then(<[&str]>::split_first) else {
        return false;
    };
    awk_program_reads(program)
        && files
            .iter()
            .all(|file| !file.is_empty() && (*file == "-" || !file.starts_with('-')))
}

/// `NAME=VALUE` with a plain name.
pub(super) fn awk_assignment(text: &str) -> bool {
    text.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// Whether an awk program writes no file and runs no program. The check reads the raw
/// text, not awk's grammar, so a string or a regular expression cannot hide a word from it:
///
/// - no `system` and no `getline` anywhere, so no command runs and no other input is read;
/// - no `extension`, which loads a library in old gawk versions;
/// - no `@`, which loads gawk extensions and source files;
/// - no `|` other than `||`, so no output or input pipe;
/// - no `>` after the first `{`. Output redirection is only in `print` and `printf`, which
///   are only inside an action. A `>` before the first `{` is in the first pattern, where it
///   compares, such as `NR>1 { print }`.
pub(super) fn awk_program_reads(program: &str) -> bool {
    let after_action = program.find('{').map_or("", |at| &program[at..]);
    !program.trim().is_empty()
        && !program.contains(['\0', '@'])
        && !program.contains("system")
        && !program.contains("getline")
        && !program.contains("extension")
        && !program.replace("||", "").contains('|')
        && !after_action.contains('>')
}

/// Git commands that only read.
pub(super) const GIT_READ_ONLY: &[&str] = &[
    "status",
    "diff",
    "log",
    "show",
    "blame",
    "grep",
    "ls-files",
    "rev-parse",
    "for-each-ref",
    "show-ref",
    "ls-tree",
    "rev-list",
    "describe",
    "merge-base",
];

/// Why a git command from [`GIT_READ_ONLY`] may write or run a program with these arguments,
/// or `None` when it only reads. `rest` holds the words after the git command.
pub(super) fn git_read_writes<'a>(
    sub: &str,
    rest: impl Iterator<Item = &'a str> + Clone,
) -> Option<String> {
    // `--output=<file>` writes a file, and a git that reads short forms reads `--out` the
    // same way. A longer name, such as `--output-indicator-new`, is a display option.
    if rest.clone().any(|a| {
        a.strip_prefix("--").is_some_and(|long| {
            spells_long_option(
                long.split_once('=').map_or(long, |(key, _)| key),
                &["output"],
            )
        })
    }) {
        return Some(format!("git {sub} with an output file"));
    }
    // `git grep -O<program>` runs the program. Git reads the long name by any unique prefix.
    if sub == "grep"
        && rest.take_while(|a| *a != "--").any(|a| {
            // The option may sit in a cluster of short options, such as `-nO`.
            (a.starts_with('-') && !a.starts_with("--") && a.contains('O'))
                || a.strip_prefix("--").is_some_and(|long| {
                    spells_long_option(
                        long.split_once('=').map_or(long, |(key, _)| key),
                        &["open-files-in-pager"],
                    )
                })
        })
    {
        return Some("git grep with a program to open files".into());
    }
    None
}

/// Whether `git` with these literal arguments runs a command from [`GIT_READ_ONLY`] that
/// only reads. An option before the command is refused, such as `-C` or `-c`.
pub(crate) fn git_reads(args: &[&str]) -> bool {
    args.split_first().is_some_and(|(sub, rest)| {
        GIT_READ_ONLY.contains(sub) && git_read_writes(sub, rest.iter().copied()).is_none()
    })
}

/// Whether `git` with these literal arguments prints only object names or branch names:
/// `git rev-parse` with `--short`, `--verify`, `--quiet` or `--abbrev-ref`, and revisions that
/// do not start with `-` and hold no blank. So its output, split into words, never holds an
/// option.
pub(crate) fn git_names_revision(args: &[&str]) -> bool {
    let Some(("rev-parse", rest)) = args.split_first().map(|(sub, rest)| (*sub, rest)) else {
        return false;
    };
    let mut revisions = 0;
    for arg in rest {
        match *arg {
            "--short" | "--verify" | "-q" | "--quiet" | "--abbrev-ref" => {}
            short
                if short
                    .strip_prefix("--short=")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => {}
            revision
                if !revision.is_empty()
                    && !revision.starts_with('-')
                    && !revision.chars().any(char::is_whitespace) =>
            {
                revisions += 1;
            }
            _ => return false,
        }
    }
    revisions > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_forms_only_read() {
        for (program, args) in [
            ("date", &[][..]),
            ("date", &["-u", "+%s"]),
            ("date", &["-d", "2026-01-01", "+%F"]),
            ("date", &["--iso-8601=seconds"]),
            ("date", &["-Iminutes", "--utc"]),
            ("date", &["--rfc-3339=ns"]),
            ("date", &["-r", "Cargo.toml"]),
            ("sed", &["-n", "10,20p", "a.txt"]),
            ("sed", &["-n", "$p", "a.txt"]),
            ("sed", &["--quiet", "5,$p", "a.txt", "b.txt"]),
            ("sed", &["-n", "3p"]),
            ("cut", &["-d:", "-f1", "a.txt"]),
        ] {
            assert!(reads_only(program, args), "{program} {args:?}");
        }
        for (program, args) in [
            ("date", &["-s", "2020-01-01"][..]),
            ("date", &["--set=2020-01-01"]),
            ("date", &["0101"]),
            ("date", &["-d"]),
            ("date", &["-f", "dates.txt"]),
            ("date", &["-Ifoo"]),
            ("sed", &["10,20p", "a.txt"]),
            ("sed", &["-n", "s/a/b/p", "a.txt"]),
            ("sed", &["-n", "1w", "a.txt"]),
            ("sed", &["-n", "1,5w out.txt", "a.txt"]),
            ("sed", &["-n", "$,3p", "a.txt"]),
            ("sed", &["-n", "p", "a.txt"]),
            ("sed", &["-n", "1p", "-i", "a.txt"]),
            ("sed", &["-i", "-n", "1p", "a.txt"]),
            ("node", &["a.js"]),
        ] {
            assert!(!reads_only(program, args), "{program} {args:?}");
        }
    }

    #[test]
    fn jq_and_json_tool_read_forms() {
        for args in [
            &[".", "a.json"][..],
            &["-r", ".items[] | .name", "a.json", "b.json"],
            &["-rc", "--arg", "k", "v", ".[$k]", "a.json"],
            &["--indent", "4", "--sort-keys", ".", "a.json"],
            &["-n", "1 + 1"],
        ] {
            assert!(reads_only("jq", args), "jq {args:?}");
        }
        for args in [
            &[][..],
            &["-i", ".x", "a.json"],
            &["--in-place", ".x", "a.json"],
            &["-r"],
            &["--indent", "x", ".", "a.json"],
            &["-f", "prog.jq", "a.json"],
            &["--arg", "k"],
            &["-rx", ".", "a.json"],
            &["--rawfile", "k", "a.txt", "."],
        ] {
            assert!(!reads_only("jq", args), "jq {args:?}");
        }
        assert_eq!(
            json_tool(&["-m", "json.tool", "a.json"]),
            Some(JsonTool::Bare)
        );
        assert_eq!(
            json_tool(&["-I", "-m", "json.tool", "--sort-keys", "a.json"]),
            Some(JsonTool::Isolated)
        );
        assert_eq!(
            json_tool(&["-I", "-B", "-m", "json.tool", "--indent", "2"]),
            Some(JsonTool::Isolated)
        );
        for args in [
            &["-m", "json.tool", "a.json", "b.json"][..],
            &["-I", "-m", "json.tool", "a.json", "out.json"],
            &["-m", "json.tool", "--sort", "a.json"],
            &["-c", "import json"],
            &["-m", "json", "a.json"],
            &["-I", "-m"],
            &["script.py", "-m", "json.tool"],
            &["-X", "dev", "-m", "json.tool"],
        ] {
            assert_eq!(json_tool(args), None, "python3 {args:?}");
            assert!(!reads_only("python3", args), "python3 {args:?}");
        }
        assert!(!reads_only("python3", &["-m", "json.tool", "a.json"]));
        assert!(reads_only("python3", &["-I", "-m", "json.tool", "a.json"]));
        assert!(bare_json_tool("python3 -m json.tool a.json"));
        for command in [
            "python3 -I -m json.tool a.json",
            "python3 -m json.tool a.json > b.json",
            "X=1 python3 -m json.tool a.json",
            "python3 -m json.tool a.json; true",
            "python3 -m json.tool \"$f\"",
        ] {
            assert!(!bare_json_tool(command), "{command}");
        }
    }

    #[test]
    fn python_modules_in_a_folder_are_found() {
        let scratch = adlc_conformance::fixture::Scratch::temp("py-modules");
        let base = scratch.path.clone();
        std::fs::create_dir_all(base.join("docs")).unwrap();
        std::fs::write(base.join("data.json"), "{}").unwrap();
        assert!(!python_modules_in(&base));
        std::fs::create_dir_all(base.join("pkg")).unwrap();
        assert!(
            !python_modules_in(&base),
            "a folder without __init__ is no package"
        );
        std::fs::write(base.join("pkg/__init__.py"), "").unwrap();
        assert!(python_modules_in(&base));
        std::fs::remove_dir_all(base.join("pkg")).unwrap();
        std::fs::create_dir_all(base.join("ext")).unwrap();
        std::fs::write(base.join("ext/__init__.abi3.so"), "").unwrap();
        assert!(python_modules_in(&base), "an extension module package");
        std::fs::remove_dir_all(base.join("ext")).unwrap();
        for name in ["argparse.py", "json.pyc", "fast.cpython-312.so", "Tool.PY"] {
            std::fs::write(base.join(name), "").unwrap();
            assert!(python_modules_in(&base), "{name}");
            std::fs::remove_file(base.join(name)).unwrap();
        }
        assert!(python_modules_in(&base.join("missing")));
    }

    #[test]
    fn write_redirects_are_found() {
        for command in [
            "cat a > b",
            "cat a >> b",
            "ls &> b",
            "ls >& b",
            "ls >| b",
            "ls 2>&-x",
        ] {
            assert!(has_write_redirect(command), "{command}");
        }
        for command in ["ls > '/dev/null'", "ls >/dev/null/x", "ls > /dev/nul"] {
            assert!(has_write_redirect(command), "{command}");
        }
        for command in [
            "cat a",
            "ls 2>&1",
            "cat < a",
            "echo '>'",
            "git status >&2",
            "date > /dev/null",
            "date >/dev/null 2>&1",
            "date &> /dev/null",
            "date 2>>/dev/null",
        ] {
            assert!(!has_write_redirect(command), "{command}");
        }
    }

    #[test]
    fn top_level_parts_split_only_plain_lists() {
        assert_eq!(
            top_level_parts("git add -- a && git commit -m 'x; y' -- a").unwrap(),
            ["git add -- a", "git commit -m 'x; y' -- a"]
        );
        assert_eq!(
            top_level_parts("git status; cat a | head -1 || true\nls 2>&1;").unwrap(),
            ["git status", "cat a | head -1", "true", "ls 2>&1"]
        );
        for command in [
            "git status",
            "cat a | head",
            "git add -- a & git commit -m x -- a",
            "git add -- $(cat f) && true",
            "git add -- \"$f\" && true",
            "(cd x; ls) && true",
            "{ ls; } && true",
            "ls && `id`",
            "cat a\\\n && true",
            "ls # c\nls",
            "cat <<EOF && true\nx\nEOF",
            "ls && && ls",
            "&& ls",
            "ls && ",
            "case a in a) ls;; esac",
            "echo 'open && ls",
            &"ls; ".repeat(33),
        ] {
            assert_eq!(top_level_parts(command), None, "{command}");
        }
    }
}
