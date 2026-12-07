//! Visible risks in shell commands whose write targets are unknown.

use crate::normalise::{PathError, normalise};
use crate::resolve::{resolve, resolve_path};
use crate::shell::{DISCARDS, has_drive};

pub(crate) const MAX_DISK_WORK: usize = 1024;
const MAX_DIRECTORIES: usize = 32;
pub(crate) const WRAPPED_TRANSFER_RISK: &str =
    "contains a wrapped copy or move that may carry links";
pub(crate) const ANSI_PATH_RISK: &str = "contains an ANSI-C word with a path-character escape";

// Internal one-byte markers survive quote joins without becoming shell globs.
// Raw shell input with these bytes is refused before it reaches this scan.
pub(crate) fn has_glob_markers(text: &str) -> bool {
    text.contains(['\u{1}', '\u{2}', '\u{3}'])
}

fn literal_glob(c: char) -> char {
    match c {
        '*' => '\u{1}',
        '?' => '\u{2}',
        '[' => '\u{3}',
        c => c,
    }
}

pub(crate) fn mask_literal_globs(text: &str) -> String {
    text.chars().map(literal_glob).collect()
}

fn unmask_globs(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{1}' => '*',
            '\u{2}' => '?',
            '\u{3}' => '[',
            c => c,
        })
        .collect()
}

pub(crate) fn mask_quoted_globs(text: &str) -> String {
    let mut quote = None;
    let mut escaped = false;
    text.chars()
        .map(|c| {
            if escaped {
                escaped = false;
                return literal_glob(c);
            }
            if c == '\\' && quote != Some('\'') {
                escaped = true;
            } else if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if quote.is_some() {
                return literal_glob(c);
            }
            c
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) enum Piece<'a> {
    Word(&'a str),
    Boundary,
    Quote,
    Redirect,
}

/// Braces never hide whitespace, quotes or command boundaries in code.
pub(crate) fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut result = Vec::new();
    let mut start = 0;
    for (at, c) in text.char_indices() {
        if !(c.is_whitespace() || ";&|()<>`\"'".contains(c)) {
            continue;
        }
        if start < at {
            push_word(&mut result, &text[start..at]);
        }
        let redirect_amp =
            c == '&' && (text[..at].ends_with(['<', '>']) || text[at + 1..].starts_with('>'));
        if ";&|()\n`".contains(c) && !redirect_amp {
            result.push(Piece::Boundary);
        } else if matches!(c, '\'' | '"') {
            result.push(Piece::Quote);
        } else if matches!(c, '<' | '>') {
            result.push(Piece::Redirect);
        }
        start = at + c.len_utf8();
    }
    if start < text.len() {
        push_word(&mut result, &text[start..]);
    }
    result
}

fn push_word<'a>(pieces: &mut Vec<Piece<'a>>, word: &'a str) {
    pieces.push(if matches!(word, "{" | "}") {
        Piece::Boundary
    } else {
        Piece::Word(word)
    });
}

/// The full shell reader rejects substitutions. Still recognize an unreadable
/// printf variable name before that parse error can fall through to broad rules.
pub(crate) fn dynamic_printf_variable(command: &str) -> bool {
    let pieces = pieces(command);
    for (at, piece) in pieces.iter().enumerate() {
        if !matches!(piece, Piece::Word(word) if word.rsplit('/').next() == Some("printf")) {
            continue;
        }
        let mut args = pieces[at + 1..].iter();
        while let Some(piece) = args.next() {
            match piece {
                Piece::Boundary => break,
                Piece::Quote | Piece::Redirect => {}
                Piece::Word(word) => {
                    let name = if *word == "-v" {
                        match args.find(|piece| !matches!(piece, Piece::Quote)) {
                            Some(Piece::Word(name)) => *name,
                            _ => return true,
                        }
                    } else if let Some(name) = word.strip_prefix("-v") {
                        name
                    } else {
                        continue;
                    };
                    if name.contains(['$', '*', '?', '[', '{', '~']) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn workdir_risk(workdir: Option<&str>, root: &str) -> Option<String> {
    if let Some(workdir) = workdir.filter(|dir| !dir.is_empty())
        && (variable_path(workdir) || resolve(root, Some(workdir), ".").is_err())
    {
        return Some(format!(
            "has a workdir `{workdir}` not known to be inside the worktree"
        ));
    }
    None
}

#[cfg(test)]
fn runner_risk(program: &str, words: &[String], cwd: Option<&str>, root: &str) -> Option<String> {
    let mut disk_work = MAX_DISK_WORK;
    let runner = crate::shell::Runner {
        program: program.into(),
        words: words.to_vec(),
        glob_words: words.to_vec(),
        program_word: 0,
        ansi_escape: false,
        cargo_may_edit: false,
        folders: vec![],
    };
    runner_risk_with_budget(&runner, cwd, root, &mut disk_work)
}

/// Check runner paths, sharing one call's budget across commands and folders.
pub(crate) fn runner_risk_with_budget(
    runner: &crate::shell::Runner,
    cwd: Option<&str>,
    root: &str,
    disk_work: &mut usize,
) -> Option<String> {
    runner_risk_inner(runner, cwd, root, disk_work).map(|why| unmask_globs(&why))
}

fn runner_risk_inner(
    runner: &crate::shell::Runner,
    cwd: Option<&str>,
    root: &str,
    disk_work: &mut usize,
) -> Option<String> {
    let program = runner.program.as_str();
    let program_word = runner.program_word;
    if let Some(risk) = workdir_risk(cwd, root) {
        return Some(risk);
    }
    if git_dir_risk(".", cwd, root).is_some() {
        return Some(format!(
            "runs from the frozen .git directory `{}`",
            cwd.unwrap_or(".")
        ));
    }
    let mut cargo_options = program == "cargo";
    let mut config_next = false;
    for (at, word) in runner.words.iter().enumerate() {
        if at == program_word {
            continue;
        }
        if named_variable(word) {
            return Some(format!("contains a named variable in `{word}`"));
        }
        let config_value =
            at > program_word && cargo_options && (config_next || word.starts_with("--config="));
        if at > program_word && cargo_options {
            if config_next {
                config_next = false;
            } else if word == "--" {
                cargo_options = false;
            } else {
                config_next = word == "--config";
            }
        }
        if config_value && word.contains('\\') {
            return Some("contains a Cargo --config value with a backslash escape".into());
        }
        let spellings = runner_spellings(&runner.glob_words[at]);
        let mut scanned = Vec::new();
        for text in &spellings {
            let mut fragments = vec![text.as_str()];
            // Only option lists in assignments and Cargo config values get
            // split. Ordinary test filters keep their spaces and quote joins.
            let value = if at < program_word {
                text.split_once('=').map(|(_, value)| value)
            } else if config_value {
                Some(text.strip_prefix("--config=").unwrap_or(text))
            } else {
                None
            };
            if let Some(value) = value {
                fragments.extend(pieces(value).into_iter().filter_map(|piece| match piece {
                    Piece::Word(word) => Some(word),
                    Piece::Boundary | Piece::Quote | Piece::Redirect => None,
                }));
            }
            for fragment in fragments {
                for path in path_pieces(fragment) {
                    if scanned.contains(&path) {
                        continue;
                    }
                    scanned.push(path);
                    if let Some(risk) =
                        path_risk(path, cwd, root, false, disk_work, program == "go", true)
                    {
                        return Some(risk);
                    }
                }
            }
        }
    }
    None
}

fn runner_spellings(word: &str) -> Vec<String> {
    let unescaped = word.replace('\\', "");
    let joined = word.replace(['\'', '"'], "");
    let joined_unescaped = unescaped.replace(['\'', '"'], "");
    let mut spellings = vec![word.to_string(), unescaped, joined, joined_unescaped];
    for at in 0..spellings.len() {
        // The shell reader keeps the `$` before dollar-prefixed quotes. Scan
        // without that marker too, but keep named variables for path checks.
        let mut unprefixed = String::new();
        let mut chars = spellings[at].chars().peekable();
        while let Some(c) = chars.next() {
            if c != '$'
                || chars
                    .peek()
                    .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '_' | '{'))
            {
                unprefixed.push(c);
            }
        }
        if !spellings.contains(&unprefixed) {
            spellings.push(unprefixed);
        }
    }
    spellings
}

/// Scan text, including quoted code, without running a shell.
pub(crate) fn risk(command: &str, workdir: Option<&str>, root: &str) -> Option<String> {
    if has_glob_markers(command) {
        return Some("contains unsupported control characters in shell words".into());
    }
    if crate::shell::has_ansi_escape(command) {
        return Some(ANSI_PATH_RISK.into());
    }
    scan_risk(&mask_quoted_globs(command), workdir, root).map(|why| unmask_globs(&why))
}

/// The longest command text of a tool call that the broad scan reads.
pub(crate) const MAX_TOOL_COMMAND: usize = 64 * 1024;

/// Scan the command text of a tool call that the guard cannot read, such as PowerShell or
/// an MCP tool with a command key (contract section 8, "Broad steps: tools the guard cannot
/// read"). The text gets the shell scan of `risk`. The guard does not know the language of
/// the text, so it fails closed: it also reads the text with code punctuation as word
/// breaks, with PowerShell and cmd escapes removed, and with Windows path forms. `windows`
/// marks a PowerShell or cmd tool, where a leading `\` and `C:name` are paths.
pub(crate) fn tool_command_risk(
    command: &str,
    workdir: Option<&str>,
    root: &str,
    windows: bool,
) -> Option<String> {
    if command.len() > MAX_TOOL_COMMAND {
        return Some(format!(
            "is longer than {MAX_TOOL_COMMAND} bytes, which the scan does not read"
        ));
    }
    if let Some(risk) = risk(command, workdir, root) {
        return Some(risk);
    }
    let unescaped: String = command
        .chars()
        .filter(|c| !matches!(c, '`' | '^'))
        .collect();
    let mut disk_work = MAX_DISK_WORK;
    for text in [command, unescaped.as_str()] {
        if let Some(risk) = foreign_risk(text, workdir, root, windows, &mut disk_work) {
            return Some(risk);
        }
    }
    None
}

/// Characters that separate words or values in other shells and languages, but not in a
/// path. `$`, `~`, `.`, `/`, `\`, `:`, `*`, `?` and `-` stay, as they start or join a path.
const FOREIGN_BREAKS: &str = "()[]{},;=+<>|&!'\"`@%^";

/// Escapes that spell the `.` of `.git` in common languages, in lower case.
const GIT_ESCAPES: &[&str] = &["\\x2egit", "\\u002egit", "\\056git", "%2egit", "\\x2e\\x67"];

fn foreign_risk(
    text: &str,
    workdir: Option<&str>,
    root: &str,
    windows: bool,
    disk_work: &mut usize,
) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if let Some(escape) = GIT_ESCAPES.iter().find(|escape| lower.contains(**escape)) {
        return Some(format!("spells `.git` with the escape `{escape}`"));
    }
    if let Some(variable) = environment_path(&lower) {
        return Some(format!(
            "contains a path starting with the environment variable `{variable}`"
        ));
    }
    if let Some(name) = git_segment(text) {
        return Some(format!(
            "names `.git` as `{name}`, and the guard cannot read the language of the command"
        ));
    }
    for word in text.split(|c: char| c.is_whitespace() || FOREIGN_BREAKS.contains(c)) {
        if word.is_empty() || word.contains("://") {
            continue;
        }
        if let Some(risk) = windows_path_risk(word, windows) {
            return Some(risk);
        }
        for piece in path_pieces(word) {
            // `name:` is a key or a label in code. `C:\` and `C:/` stay drive paths.
            if has_drive(piece) && !piece[2..].starts_with(['/', '\\']) {
                continue;
            }
            if let Some(risk) = path_risk(piece, workdir, root, false, disk_work, false, false) {
                return Some(risk);
            }
        }
    }
    None
}

/// A PowerShell `$env:NAME` or cmd `%NAME%` variable in lower-case `text` that starts a
/// path: a separator follows it, or its name holds `home`, `profile` or `appdata`.
fn environment_path(text: &str) -> Option<&str> {
    let name_at = |at: usize| {
        let len = text[at..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(text.len() - at);
        (len > 0).then(|| (&text[at..at + len], &text[at + len..]))
    };
    let homes = |name: &str| {
        ["home", "profile", "appdata"]
            .iter()
            .any(|home| name.contains(home))
    };
    for (at, _) in text.match_indices("$env:") {
        if let Some((name, rest)) = name_at(at + 5)
            && (homes(name) || rest.starts_with(['/', '\\']))
        {
            return Some(&text[at..at + 5 + name.len()]);
        }
    }
    for (at, _) in text.match_indices('%') {
        if let Some((name, rest)) = name_at(at + 1)
            && let Some(rest) = rest.strip_prefix('%')
            && (homes(name) || rest.starts_with(['/', '\\']))
        {
            return Some(&text[at..at + name.len() + 2]);
        }
    }
    None
}

/// A path segment of `text` that can name `.git`: `.git` or its short name `git~1`, in any
/// letter case and with trailing dots or spaces, or a glob with a letter of `git` that
/// matches `.git` without the shell's leading-dot rule. Separators are `/`, `\`, white
/// space and code punctuation.
fn git_segment(text: &str) -> Option<&str> {
    text.split(|c: char| {
        !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '*' | '?' | '[' | ']' | '~'))
    })
    .flat_map(|part| part.split(char::is_whitespace).chain([part]))
    .map(|segment| segment.trim_start().trim_end_matches(['.', ' ']))
    .find(|name| {
        let lower = name.to_ascii_lowercase();
        lower == ".git"
            || lower == "git~1"
            || (lower.contains(['*', '?', '['])
                && lower.contains(['g', 'i', 't'])
                && crate::glob::matches(&wide_segment(&lower), ".git"))
    })
}

/// Windows path forms that the shell scan does not read: UNC and device paths, provider paths such as
/// `HKCU:\`, and rooted `\name\…` paths. For PowerShell and cmd, also a bare rooted `\…`
/// and a drive-relative `C:name`.
fn windows_path_risk(word: &str, windows: bool) -> Option<String> {
    let bytes = word.as_bytes();
    let rooted_name = word
        .strip_prefix('\\')
        .filter(|rest| !rest.starts_with('\\'))
        .and_then(|rest| rest.split(['\\', '/']).next().map(|first| (rest, first)));
    let risky = word.starts_with("\\\\")
        || word.contains("::\\")
        || word.contains("::/")
        || (bytes.len() > 2
            && bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count() >= 2
            && word
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .starts_with(":\\"))
        || rooted_name
            .is_some_and(|(rest, first)| windows || (first.len() >= 2 && rest.len() > first.len()))
        || (windows && word == "\\")
        || (windows && has_drive(word) && bytes.len() > 2 && !matches!(bytes[2], b'/' | b'\\'));
    risky.then(|| format!("contains a Windows path `{word}` not known to be inside the worktree"))
}

fn scan_risk(command: &str, workdir: Option<&str>, root: &str) -> Option<String> {
    if let Some(risk) = workdir_risk(workdir, root) {
        return Some(risk);
    }
    if command.contains("dotglob") {
        return Some("contains dotglob, which can make globs include .git".into());
    }

    // Check raw, unescaped and quote-joined spellings. Backslashes may hide
    // command names as escapes or separate another interpreter's path parts.
    let unescaped = command.replace('\\', "");
    let joined = command.replace(['\'', '"'], "");
    let joined_unescaped = unescaped.replace(['\'', '"'], "");
    let unprefixed = dollar_quote_spelling(&joined);
    let unprefixed_unescaped = dollar_quote_spelling(&joined_unescaped);
    let mut disk_work = MAX_DISK_WORK;
    let mut scanned = Vec::new();
    for text in [
        command,
        &unescaped,
        &joined,
        &joined_unescaped,
        &unprefixed,
        &unprefixed_unescaped,
    ] {
        if scanned.contains(&text) {
            continue;
        }
        scanned.push(text);
        let pieces = pieces(text);
        let mut directories = vec![workdir.map(str::to_string)];
        let mut unknown_directory = false;
        let mut directory_next = false;
        let mut redirect_next = false;
        let mut command_position = true;
        let mut program = "";
        let mut wrapper = "";
        let mut option_value_next = false;
        let mut wrapped = false;
        let mut command_lookup = false;
        let mut previous = "";
        for (at, piece) in pieces.iter().enumerate() {
            let word = match piece {
                Piece::Boundary => {
                    // An escaped semicolon ends a find action, not find itself.
                    let find_action_end =
                        matches!(program, "find" | "gfind" | "bfs") && previous == "\\";
                    if directory_next {
                        return Some("contains a directory change with no folder, which goes to the home folder".into());
                    }
                    directory_next = false;
                    redirect_next = false;
                    command_position = !find_action_end;
                    if !find_action_end {
                        program = "";
                    }
                    wrapper = "";
                    option_value_next = false;
                    wrapped = false;
                    command_lookup = false;
                    previous = "";
                    continue;
                }
                Piece::Quote => {
                    if directory_next
                        && !redirect_next
                        && matches!(pieces.get(at + 1), Some(Piece::Quote))
                    {
                        return Some("contains a directory change to an unknown folder".into());
                    }
                    if previous == "-c" {
                        command_position = true;
                    }
                    continue;
                }
                Piece::Redirect => {
                    redirect_next = directory_next;
                    continue;
                }
                Piece::Word(word) => *word,
            };
            if word == "CDPATH" || word.starts_with("CDPATH=") || word.starts_with("CDPATH+=") {
                return Some("sets CDPATH, which can move cd".into());
            }
            if word == "GLOBIGNORE"
                || word.starts_with("GLOBIGNORE=")
                || word.starts_with("GLOBIGNORE+=")
            {
                return Some(
                    "sets or exports GLOBIGNORE, which can make globs include .git".into(),
                );
            }
            let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
            let call = name.rsplit(['.', ':']).next().unwrap_or(name);
            let is_command = command_position && !option_value_next;
            command_lookup |= is_command && wrapper == "command" && matches!(word, "-v" | "-V");
            let copy_links = || {
                crate::shell::copy_may_carry_links(
                    pieces[at + 1..]
                        .iter()
                        .take_while(|piece| !matches!(piece, Piece::Boundary))
                        .filter_map(|piece| match piece {
                            Piece::Word(word) => Some(*word),
                            _ => None,
                        }),
                )
            };
            if is_command
                && wrapped
                && !command_lookup
                && (name == "mv" || name == "cp" && copy_links())
            {
                return Some(WRAPPED_TRANSFER_RISK.into());
            }
            if matches!(name, "ln" | "mklink")
                || (matches!(name, "link" | "ditto") && is_command)
                || matches!(
                    call,
                    "symlink" | "symlinkat" | "symlinkSync" | "symlink_sync" | "symlink_to"
                )
                || (name == "cp"
                    && pieces[at + 1..]
                        .iter()
                        .take_while(|piece| !matches!(piece, Piece::Boundary))
                        .any(|piece| matches!(piece, Piece::Word(word) if copy_link_option(word))))
            {
                return Some(format!("contains a link command `{word}`"));
            }
            for path in path_pieces(word) {
                for cwd in &directories {
                    if let Some(risk) = path_risk(
                        path,
                        cwd.as_deref(),
                        root,
                        unknown_directory,
                        &mut disk_work,
                        false,
                        false,
                    ) {
                        return Some(risk);
                    }
                }
            }
            if directory_next {
                if redirect_next {
                    redirect_next = false;
                    continue;
                }
                if (word.bytes().all(|b| b.is_ascii_digit())
                    || (word.starts_with('{') && word.ends_with('}')))
                    && matches!(pieces.get(at + 1), Some(Piece::Redirect))
                {
                    continue;
                }
                if word == "-" {
                    return Some("contains a directory change to an unknown folder".into());
                }
                // Options do not supply the missing folder of a bare cd.
                if word.starts_with('-') {
                    previous = word;
                    continue;
                }
                directory_next = false;
                if word.contains(['$', '*', '?', '[', '{', '~']) || word.starts_with(['-', '+']) {
                    unknown_directory = true;
                } else {
                    // A failed cd can leave any earlier folder current. Pipes
                    // and background commands can run from those folders too.
                    let mut more = Vec::new();
                    for cwd in &directories {
                        let Ok(paths) = resolve(root, cwd.as_deref(), word) else {
                            return Some(format!("has an unresolved directory change to `{word}`"));
                        };
                        more.extend(paths.written.into_iter().map(Some));
                    }
                    for cwd in more {
                        if !directories.contains(&cwd) {
                            directories.push(cwd);
                        }
                    }
                    if directories.len() > MAX_DIRECTORIES {
                        return Some("exceeds the directory-change scan limit".into());
                    }
                }
            }
            if command_position {
                if option_value_next {
                    option_value_next = false;
                } else if wrapper_option_value(wrapper, word) {
                    option_value_next = true;
                } else if matches!(
                    name,
                    "command"
                        | "builtin"
                        | "env"
                        | "sudo"
                        | "xargs"
                        | "exec"
                        | "time"
                        | "nohup"
                        | "timeout"
                        | "nice"
                        | "xcrun"
                ) {
                    wrapper = name;
                    wrapped = true;
                } else if !(matches!(
                    name,
                    "!" | "if" | "then" | "do" | "else" | "while" | "until"
                ) || word.starts_with('-')
                    || word.contains('=')
                    || (wrapper == "timeout" && word.starts_with(|c: char| c.is_ascii_digit())))
                {
                    directory_next = matches!(name, "cd" | "pushd");
                    if !matches!(program, "find" | "gfind" | "bfs") {
                        program = name;
                    }
                    wrapper = "";
                    command_position = false;
                }
            }
            // Only find gives these arguments command position.
            if matches!(program, "find" | "gfind" | "bfs")
                && matches!(word, "-exec" | "-execdir" | "-ok" | "-okdir")
            {
                command_position = true;
                wrapper = "";
                wrapped = true;
            }
            previous = word;
        }
        if directory_next {
            return Some(
                "contains a directory change with no folder, which goes to the home folder".into(),
            );
        }
    }
    None
}

/// A separate option value does not consume the wrapped command's position.
fn wrapper_option_value(wrapper: &str, word: &str) -> bool {
    match wrapper {
        "xcrun" => matches!(word, "-sdk" | "--sdk" | "-toolchain" | "--toolchain"),
        "nice" => matches!(word, "-n" | "--adjustment"),
        "timeout" => matches!(word, "-s" | "-k" | "--signal" | "--kill-after"),
        "env" => matches!(word, "-u" | "-C" | "--unset" | "--chdir"),
        "sudo" => matches!(
            word,
            "-u" | "-g"
                | "-C"
                | "-D"
                | "-h"
                | "-p"
                | "-U"
                | "-r"
                | "-t"
                | "--user"
                | "--group"
                | "--close-from"
                | "--chdir"
                | "--host"
                | "--prompt"
                | "--other-user"
                | "--role"
                | "--type"
        ),
        "xargs" => matches!(
            word,
            "-n" | "-L"
                | "-P"
                | "-I"
                | "-d"
                | "-E"
                | "-s"
                | "-a"
                | "--max-args"
                | "--max-lines"
                | "--max-procs"
                | "--replace"
                | "--delimiter"
                | "--eof"
                | "--max-chars"
                | "--arg-file"
        ),
        "exec" => word == "-a",
        _ => false,
    }
}

/// Dollar-prefixed quote segments join like quotes; ordinary parameters stay intact.
fn dollar_quote_spelling(word: &str) -> String {
    let mut chars = word.chars().peekable();
    let mut result = String::new();
    while let Some(c) = chars.next() {
        if c != '$'
            || chars
                .peek()
                .is_some_and(|next| next.is_ascii_alphanumeric() || "_{(?!@*#$-".contains(*next))
        {
            result.push(c);
        }
    }
    result
}

/// Options may glue a path after one letter, `=`, or `:`. Keep drive paths
/// and brace expressions whole so their syntax does not hide a risk.
fn path_pieces(word: &str) -> Vec<&str> {
    let mut result = vec![word];
    if let Some(option) = word.strip_prefix('-').filter(|s| !s.starts_with('-'))
        && let Some(letter) = option.chars().next()
    {
        result.push(&option[letter.len_utf8()..]);
    }
    let mut start = 0;
    let mut braces = 0_usize;
    for (at, c) in word.char_indices() {
        match c {
            '{' => braces += 1,
            '}' => braces = braces.saturating_sub(1),
            _ => {}
        }
        if braces == 0
            && matches!(c, '=' | ':' | ',')
            && !(c == ':' && (has_drive(&word[start..]) || word[at + 1..].starts_with("//")))
        {
            result.push(&word[start..at]);
            start = at + c.len_utf8();
        }
    }
    if start != 0 {
        result.push(&word[start..]);
    }
    result.extend(parameter_defaults(word));
    result
}

/// Default, alternate and replacement values in parameter expansions can be paths.
fn parameter_defaults(word: &str) -> Vec<&str> {
    let mut defaults = Vec::new();
    let mut rest = word;
    while let Some(at) = rest.find("${") {
        rest = &rest[at + 2..];
        let parameter = rest.strip_prefix('!').unwrap_or(rest);
        let name = parameter
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(parameter.len())
            .max(usize::from(
                parameter.starts_with(['@', '*', '#', '?', '$', '-']),
            ));
        let mut after = &parameter[name..];
        if let Some(subscript) = after.strip_prefix('[') {
            let Some((_, suffix)) = subscript.split_once(']') else {
                continue;
            };
            after = suffix;
        }
        let after = after.strip_prefix(':').unwrap_or(after);
        let value = if let Some(pattern) = after.strip_prefix('/') {
            let pattern = pattern.strip_prefix(['/', '#', '%']).unwrap_or(pattern);
            pattern.split_once('/').map(|(_, replacement)| replacement)
        } else {
            after.strip_prefix(['-', '=', '+', '?'])
        };
        let Some(value) = value else {
            continue;
        };
        let mut depth = 1_usize;
        let end = value
            .char_indices()
            .find(|&(_, c)| {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                depth == 0
            })
            .map_or(value.len(), |(end, _)| end);
        defaults.push(&value[..end]);
    }
    defaults
}

fn path_risk(
    word: &str,
    cwd: Option<&str>,
    root: &str,
    unknown_directory: bool,
    disk_work: &mut usize,
    go_pattern: bool,
    final_glob: bool,
) -> Option<String> {
    let paths = match brace_paths(word, disk_work) {
        Ok(paths) => paths,
        Err(why) => return Some(format!("contains a brace word `{word}` that {why}")),
    };
    paths.into_iter().find_map(|path| {
        plain_path_risk(
            &path,
            cwd,
            root,
            unknown_directory,
            disk_work,
            go_pattern,
            final_glob,
        )
    })
}

/// Expand comma alternatives separately from the text scanner. An unmatched
/// brace remains text; a parameter expression is not a brace alternative.
fn brace_paths(word: &str, work: &mut usize) -> Result<Vec<String>, &'static str> {
    let mut pending = vec![word.to_string()];
    let mut result = Vec::new();
    while let Some(word) = pending.pop() {
        let mut opens = Vec::new();
        let mut group = None;
        for (at, c) in word.char_indices() {
            match c {
                '{' => opens.push(at),
                '}' => {
                    if let Some(start) = opens.pop()
                        && !word[..start].ends_with('$')
                        && word[start + 1..at].contains(',')
                    {
                        group = Some((start, at));
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some((start, end)) = group {
            for alternative in word[start + 1..end].split(',') {
                *work = work
                    .checked_sub(1)
                    .ok_or("exceeds the brace expansion scan limit")?;
                pending.push(format!(
                    "{}{alternative}{}",
                    &word[..start],
                    &word[end + 1..]
                ));
            }
        } else {
            result.push(word);
        }
    }
    Ok(result)
}

fn plain_path_risk(
    word: &str,
    cwd: Option<&str>,
    root: &str,
    unknown_directory: bool,
    disk_work: &mut usize,
    go_pattern: bool,
    final_glob: bool,
) -> Option<String> {
    if word.is_empty() || word.chars().all(|c| c == '/') || DISCARDS.contains(&word) {
        return None;
    }
    if word.split(['/', '\\']).any(|part| part == "..") {
        return Some(format!("contains a `..` path segment in `{word}`"));
    }
    if variable_path(word) {
        return Some(format!(
            "contains a path starting with a variable in `{word}`"
        ));
    }
    let numeric_tilde =
        word.starts_with('~') && word.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
    if word.starts_with('~') && !numeric_tilde {
        return Some(format!("contains a path starting with `~` in `{word}`"));
    }
    let path = if numeric_tilde {
        format!("./{word}")
    } else if has_drive(word) {
        word.replace('\\', "/")
    } else {
        word.to_string()
    };
    let absolute = path.starts_with('/') || has_drive(&path);
    if let Some(risk) = git_dir_risk(&path, cwd, root) {
        return Some(risk);
    }
    if let Err(error) = normalise(root, cwd, &path) {
        if matches!(
            error,
            PathError::DriveRelative { .. }
                | PathError::ShortName { .. }
                | PathError::NetworkPath { .. }
        ) {
            return Some(error.to_string());
        }
        if absolute {
            return Some(format!(
                "contains an absolute path `{word}` outside the worktree"
            ));
        }
    }
    if unknown_directory && !absolute && path.contains(['/', '\\']) {
        return Some(format!(
            "uses a relative path `{word}` after a non-literal directory change"
        ));
    }
    // Parameter expansions without a path suffix are values, not disk globs.
    let path = if path.contains('{') {
        path.split('{').next().unwrap_or("")
    } else {
        &path
    };
    // Broad disk scans retain the quoted-pattern checks required by the
    // existing contract. Runner scans expand only shell-active wildcards.
    let disk_path = if final_glob {
        path.to_string()
    } else {
        unmask_globs(path)
    };
    if !final_glob
        && has_glob_markers(path)
        && resolve_path(root, cwd, &disk_path, go_pattern).is_err()
    {
        return Some(format!(
            "contains a path `{word}` that is not known to be inside the worktree"
        ));
    }
    check_disk_path(root, cwd, &disk_path, disk_work, go_pattern, final_glob)
        .err()
        .map(|why| format!("contains a path `{word}` that {why}"))
}

fn check_disk_path(
    root: &str,
    cwd: Option<&str>,
    path: &str,
    work: &mut usize,
    go_pattern: bool,
    final_glob: bool,
) -> Result<(), &'static str> {
    const UNRESOLVED: &str = "is not known to be inside the worktree";
    let prefix = path.split(['*', '?', '[']).next().unwrap_or("");
    if prefix == path {
        resolve_path(root, cwd, &unmask_globs(path), go_pattern).map_err(|_| UNRESOLVED)?;
        return Ok(());
    }
    let parent = prefix.rsplit_once('/').map_or("", |(parent, _)| parent);
    resolve_path(root, cwd, &unmask_globs(parent), go_pattern).map_err(|_| UNRESOLVED)?;
    // Broad scans leave final globs alone: code operators can look like globs.
    if !final_glob && !path[prefix.len()..].contains('/') {
        return Ok(());
    }
    let absolute = path.starts_with('/') || has_drive(path);
    let relative = if absolute {
        normalise(root, None, path).map_err(|_| UNRESOLVED)?
    } else {
        path.to_string()
    };
    let mut places =
        vec![std::path::Path::new(root).join(if absolute { "" } else { cwd.unwrap_or("") })];
    let segments: Vec<_> = relative.split('/').filter(|s| !s.is_empty()).collect();
    for (at, segment) in segments.iter().enumerate() {
        if !final_glob && at + 1 == segments.len() && segment.contains(['*', '?', '[']) {
            break;
        }
        let mut next = Vec::new();
        for place in places {
            if *segment == "**" {
                next.extend(recursive_directories(root, place, work, go_pattern)?);
            } else if segment.contains(['*', '?', '[']) {
                // ? and bracket classes are conservatively widened to *. The
                // path-rule matcher deliberately treats them as literals.
                let pattern = wide_segment(segment);
                let entries = match std::fs::read_dir(&place) {
                    Ok(entries) => entries,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => return Err(UNRESOLVED),
                };
                for entry in entries {
                    *work = work
                        .checked_sub(1)
                        .ok_or("exceeds the glob disk scan limit")?;
                    let entry = entry.map_err(|_| UNRESOLVED)?;
                    let name = entry.file_name();
                    let name = name.to_str().ok_or(UNRESOLVED)?;
                    if crate::glob::matches(&pattern, &mask_literal_globs(name)) {
                        next.push(entry.path());
                    }
                }
            } else {
                next.push(place.join(unmask_globs(segment)));
            }
        }
        for place in &next {
            *work = work
                .checked_sub(1)
                .ok_or("exceeds the glob disk scan limit")?;
            resolve_path(root, None, place.to_str().ok_or(UNRESOLVED)?, go_pattern)
                .map_err(|_| UNRESOLVED)?;
        }
        places = next;
    }
    Ok(())
}

/// Check every encountered link, but never descend through one. The shared
/// budget bounds real entries and directories, even for a globstar walk.
fn recursive_directories(
    root: &str,
    start: std::path::PathBuf,
    work: &mut usize,
    go_pattern: bool,
) -> Result<Vec<std::path::PathBuf>, &'static str> {
    const UNRESOLVED: &str = "is not known to be inside the worktree";
    let mut pending = vec![start];
    let mut result = Vec::new();
    while let Some(place) = pending.pop() {
        *work = work
            .checked_sub(1)
            .ok_or("exceeds the glob disk scan limit")?;
        resolve_path(root, None, place.to_str().ok_or(UNRESOLVED)?, go_pattern)
            .map_err(|_| UNRESOLVED)?;
        let metadata = match std::fs::symlink_metadata(&place) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(_) => return Err(UNRESOLVED),
        };
        result.push(place.clone());
        if metadata.is_symlink() || !metadata.is_dir() {
            continue;
        }
        let entries = std::fs::read_dir(place).map_err(|_| UNRESOLVED)?;
        for entry in entries {
            *work = work
                .checked_sub(1)
                .ok_or("exceeds the glob disk scan limit")?;
            let entry = entry.map_err(|_| UNRESOLVED)?;
            let path = entry.path();
            resolve_path(root, None, path.to_str().ok_or(UNRESOLVED)?, go_pattern)
                .map_err(|_| UNRESOLVED)?;
            if entry.file_type().map_err(|_| UNRESOLVED)?.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(result)
}

fn wide_segment(segment: &str) -> String {
    let mut result = String::new();
    for c in segment.chars() {
        match c {
            '?' => result.push('*'),
            '[' => {
                result.push('*');
                // A leading ] and nested POSIX classes make finding the end
                // subtle. Widen the whole suffix rather than miss a match.
                break;
            }
            c => result.push(c),
        }
    }
    result
}

/// The root metadata entry is protected under case and Windows-name aliases too.
pub(crate) fn is_git_dir(path: &str) -> bool {
    path.split('/').next().is_some_and(|part| {
        part.trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(".git")
    })
}

fn git_dir_risk(path: &str, cwd: Option<&str>, root: &str) -> Option<String> {
    let spelling_risk = |path: &str| {
        if is_git_dir(path) {
            return true;
        }
        let first = path.split('/').next().unwrap_or("");
        // Shell globs need a literal leading dot to match a hidden entry.
        // Widen ? and bracket classes as in the bounded disk scan.
        first.starts_with('.')
            && first.contains(['*', '?', '['])
            && crate::glob::matches(&wide_segment(first).to_ascii_lowercase(), ".git")
    };
    let text = normalise(root, cwd, path).ok();
    let mut git_dir = text.as_deref().is_some_and(spelling_risk);
    if !git_dir && let Ok(paths) = resolve(root, cwd, &unmask_globs(path)) {
        git_dir = paths
            .text
            .iter()
            .chain(&paths.written)
            .any(|path| is_git_dir(path));
    }
    git_dir.then(|| format!("names the frozen .git directory in `{path}`"))
}

fn named_variable(word: &str) -> bool {
    word.match_indices('$').any(|(at, _)| {
        let rest = &word[at + 1..];
        if let Some(expression) = rest.strip_prefix('{') {
            let Some((parameter, _)) = expression.split_once('}') else {
                return true;
            };
            return parameter != "?"
                && (parameter.is_empty() || !parameter.bytes().all(|b| b.is_ascii_digit()));
        }
        rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
    })
}

fn variable_path(word: &str) -> bool {
    if word.starts_with("$HOME") || word.starts_with("${HOME}") {
        return true;
    }
    let Some(rest) = word.strip_prefix('$') else {
        return false;
    };
    let (name, suffix) = if let Some(rest) = rest.strip_prefix('{') {
        let Some(parts) = rest.split_once('}') else {
            return false;
        };
        let (expression, suffix) = parts;
        let end = expression
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(expression.len());
        let name = &expression[..end];
        if name == "HOME" {
            return true;
        }
        (name, suffix)
    } else {
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        rest.split_at(end)
    };
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && suffix.starts_with(['/', '\\'])
}

fn copy_link_option(word: &str) -> bool {
    if word.starts_with("--") {
        // The parser also treats these long-option abbreviations as links.
        (word.starts_with("--s") && "--symbolic-link".starts_with(word))
            || (word.starts_with("--l") && "--link".starts_with(word))
    } else {
        word.strip_prefix('-')
            .is_some_and(|flags| flags.contains(['s', 'l']))
    }
}

#[cfg(test)]
mod tests {
    use super::risk;
    use adlc_conformance::fixture::Scratch;

    /// Whether a row expects a risk, and a text that its reason holds.
    #[derive(Clone, Debug)]
    enum Want {
        No,
        Risk(String),
    }

    fn yes(text: &str) -> Want {
        Want::Risk(text.into())
    }

    fn check(failures: &mut Vec<String>, name: String, got: Option<String>, want: &Want) {
        let ok = match (&got, want) {
            (None, Want::No) => true,
            (Some(why), Want::Risk(text)) => why.contains(text.as_str()),
            _ => false,
        };
        if !ok {
            failures.push(format!("{name}: got {got:?}, want {want:?}"));
        }
    }

    const ROOT: &str = "/work/repo";
    const WINDOWS_ROOT: &str = r"C:\work\repo";

    #[test]
    fn the_broad_step_scan_finds_paths_and_links_it_cannot_check() {
        // (group, command, workdir, root, expected)
        let mut rows: Vec<(&str, String, Option<&str>, &str, Want)> = Vec::new();
        let mut add = |group: &'static str, commands: &[&str], want: Want| {
            for command in commands {
                rows.push((group, command.to_string(), None, ROOT, want.clone()));
            }
        };
        add(
            "parameter replacements, indirection and arrays are path pieces",
            &[
                "python3 gen.py ${X/a//tmp/x}",
                "python3 gen.py ${X//a//tmp/x}",
                "python3 gen.py ${X/#a//tmp/x}",
                "python3 gen.py ${X/%a//tmp/x}",
                "python3 gen.py ${!X:-/tmp/x}",
                "python3 gen.py ${X[0]:-/tmp/x}",
                "python3 gen.py ${!X[0]:+/tmp/x}",
            ],
            yes(""),
        );
        add(
            "parameter forms without a path",
            &[
                "python3 gen.py ${X/a/out.txt}",
                "python3 gen.py ${X[0]:-out.txt}",
                "python3 gen.py ${!X}",
            ],
            Want::No,
        );
        add(
            "ANSI-C escapes in broad steps are not decoded",
            &[
                r"python3 gen.py $'\057tmp\057x'",
                r"echo hi > $'\057tmp\057x'",
            ],
            yes("ANSI-C"),
        );
        add(
            "ANSI-C quotes without a path",
            &[
                "python3 gen.py $'out.txt'",
                r"python3 gen.py '\057tmp\057x'",
            ],
            Want::No,
        );
        add(
            "ANSI escapes deny path characters and parse errors",
            &[
                r"make $'\057'",
                r"make $'\x2f'",
                r"make $'\u002f'",
                r"make $'\U0000002f'",
                r"make $'\cA'",
                r"make $'\\'",
                "touch $'\\057tmp\\057x' \\",
                "touch $'/'tmp/x",
                "echo hi > $'/'tmp/x",
                "cp a $'/'tmp/x",
                "make $\"/\"tmp/x",
            ],
            yes(""),
        );
        add(
            "other ANSI escapes are allowed",
            &[
                r"make $'\n'",
                r"make $'\t'",
                r"make $'\r'",
                r"make $'\e'",
                r"make $'\a'",
                r"make $'\b'",
                r"make $'\f'",
                r"make $'\v'",
                r"make $'\''",
                r#"make $'\"'"#,
                r"make $'\?'",
                // A known limit: the guardrail does not decode escapes inside executed code.
                r#"eval "touch $'\057tmp\057x'""#,
            ],
            Want::No,
        );
        add(
            "find -exec and xcrun keep the command position",
            &[
                r"find src -exec ditto {} top \;",
                r"find src -execdir ditto {} top \;",
                r"find src -ok link a top \;",
                r"find src -okdir link a top \;",
                "xcrun ditto src/a/b top",
            ],
            yes("link command"),
        );
        add(
            "find and xcrun with a plain program",
            &[
                r"find src -exec grep link {} \;",
                "find src -name ditto",
                "xcrun grep ditto src/a.rs",
                "make -ok link",
            ],
            Want::No,
        );
        add(
            "a split string and xcrun --find keep the command position",
            &[
                "env -S 'ditto src/a/b top'",
                "env -S'ditto src/a/b top'",
                "xcrun --find ditto",
            ],
            yes(""),
        );
        add(
            "git globs protect the metadata",
            &[
                "python3 gen.py .g*/config",
                "python3 gen.py .gi?/hooks/pre-commit",
                "python3 gen.py .gi[t]",
                "python3 gen.py .G*",
                "python3 gen.py .*",
                "python3 gen.py /work/repo/.g*/x",
            ],
            yes("frozen .git"),
        );
        add(
            "plain stars are not git globs",
            &[
                "python3 gen.py *",
                "python3 gen.py s*",
                "python3 gen.py .gitignore",
            ],
            Want::No,
        );
        add(
            "cd redirects do not supply a folder",
            &[
                "cd 2>/dev/null; echo hi > out.txt",
                "cd > out.txt; echo hi > x",
                "builtin cd; echo hi > out.txt",
                "cd < in.txt >> log.txt; echo hi > x",
            ],
            yes("home folder"),
        );
        add(
            "cd to an unknown folder",
            &[
                "cd -; echo hi > x",
                "cd ''; echo hi > x",
                "cd -P \"\"; echo hi > x",
            ],
            yes("contains a directory change to an unknown folder"),
        );
        add(
            "cd redirects with a folder",
            &[
                "cd src 2>/dev/null; echo hi > x",
                "cd 2>/dev/null src; echo hi > x",
                "cd > log.txt src; echo hi > x",
            ],
            Want::No,
        );
        add(
            "bare cd and options-only cd go home",
            &[
                "cd",
                "cd; echo hi > out.txt",
                "cd && python3 gen.py out.txt",
                "cd -P; echo hi > out.txt",
                "cd -L -P",
                "cd --",
            ],
            yes("home"),
        );
        add(
            "cd to a folder stays",
            &[
                "cd src && echo hi > out.txt",
                "cd -P src && python3 gen.py out.txt",
            ],
            Want::No,
        );
        add(
            "ditto is a link risk in command position",
            &[
                "ditto src/a/b top",
                "ditto src/a/b top && echo hi > top/up",
                "command ditto a b",
                "bash -c 'ditto a b'",
            ],
            yes("link command"),
        );
        add("ditto as a word", &["make ditto"], Want::No);
        add(
            "git directory words are frozen",
            &[
                "python3 gen.py .git",
                "python3 gen.py .git/config",
                "python3 gen.py .GIT/config",
                "python3 gen.py .git./config",
                "python3 gen.py --basetemp=.git/adlc-next",
                "python3 gen.py /work/repo/.git/hooks/pre-commit",
            ],
            yes(".git"),
        );
        add(
            "git look-alikes are not frozen",
            &[
                "python3 gen.py .gitignore src/.git/config",
                // A drive-relative word only counts under a Windows root.
                "python3 gen.py D:x",
            ],
            Want::No,
        );
        add(
            "quoted braces and adjacent quotes do not hide paths",
            &[
                "python3 -c \"print('{')\"; python3 gen.py ../x",
                "python3 -c \"print('{')\"; python3 gen.py /outside/x",
                "awk '{print > \"/outside/x\"}' a.txt",
                "{ python3 gen.py /outside/x; }",
                "python3 gen.py .''./x",
                "python3 gen.py .\"\"./x",
                "! link a b",
                "if link a b; then :; fi",
                "timeout 5 link a b",
            ],
            yes(""),
        );
        add(
            "option values and brace paths are checked",
            &[
                "python3 gen.py -o../x",
                "python3 gen.py -o/outside/x",
                "python3 gen.py -o~/x",
                "python3 gen.py -o$HOME/x",
                "python3 gen.py --out:../x",
                "python3 gen.py ${HOME:-/tmp}/x",
                "python3 gen.py ${OUT:-x}/y",
                "python3 gen.py {/outside,x}/y",
                "python3 gen.py {.,.}./x",
            ],
            yes(""),
        );
        add(
            "plain link words, copy boundaries and operators are allowed",
            &[
                "make link",
                "python3 x.py --mode link",
                "git commit -m \"Fix broken link in docs\"",
                "cp .env.example .env && python3 -m pytest -sv",
                "cp a b; make -s",
                "cp a b && python3 manage.py runserver -l",
                "python3 -c \"print(10 / 2)\"",
                "python3 -c \"x = '/'\"",
                "python3 -c \"print(~5)\"",
            ],
            Want::No,
        );
        add(
            "visible risks are found even inside quotes",
            &[
                "bash -c 'ln -s a b'",
                "command link a b",
                "bash -c 'mklink a b'",
                "bash -c 'cp -sl a b'",
                "bash -c 'cp --symbolic-link a b'",
                "bash -c 'cp --link a b'",
                "python3 -c \"os.symlink('a', 'b')\"",
                "node -e \"fs.symlinkSync('a', 'b')\"",
                "python3 gen.py ../x",
                r"python3 gen.py ..\x",
                r"python3 gen.py a\..\x",
                r"bash -c 'l\n -s a b'",
                "python3 gen.py /outside/x",
                "python3 gen.py /work/repo2/x",
                "python3 gen.py /work/repo[2]/x",
                "python3 gen.py /work/repo*/x",
                "python3 gen.py /tmp/x",
                "python3 gen.py /dev/null/x",
                "python3 gen.py C:/outside/x",
                r"python3 gen.py C:\outside\x",
                "python3 gen.py ~/x",
                "python3 gen.py ~user/x",
                "python3 gen.py $HOME/x",
                "python3 gen.py $HOME",
                "python3 gen.py ${HOME}",
                "python3 gen.py ${HOME}/x",
                "python3 gen.py $TMPDIR/x",
                r"python3 gen.py $TMPDIR\x",
                r"python3 gen.py ${OUT}\x",
                "python3 gen.py --out=${OUT}/x",
                "python3 gen.py --out=$_OUT/x",
            ],
            yes(""),
        );
        let brace = format!("python3 gen.py {}", "{a,b}".repeat(12));
        add(
            "brace expansion uses a bounded candidate budget",
            &[brace.as_str()],
            yes("limit"),
        );
        for (wrapper, options) in [
            ("xcrun", "-sdk --sdk -toolchain --toolchain"),
            ("nice", "-n --adjustment"),
            ("timeout", "-s -k --signal --kill-after"),
            ("env", "-u -C --unset --chdir"),
            (
                "sudo",
                "-u -g -C -D -h -p -U -r -t --user --group --close-from --chdir --host --prompt --other-user --role --type",
            ),
            (
                "xargs",
                "-n -L -P -I -d -E -s -a --max-args --max-lines --max-procs --replace --delimiter --eof --max-chars --arg-file",
            ),
            ("exec", "-a"),
        ] {
            for option in options.split_whitespace() {
                let duration = if wrapper == "timeout" { " 5" } else { "" };
                let link = format!("{wrapper} {option} value{duration} ditto src/a/b top");
                let plain = format!("{wrapper} {option} value{duration} grep link src/a.rs");
                add(
                    "wrapper option values keep the command position",
                    &[link.as_str()],
                    yes("link command"),
                );
                add(
                    "wrapper option values before a plain program",
                    &[plain.as_str()],
                    Want::No,
                );
            }
        }
        for program in ["find", "gfind", "bfs"] {
            for end in [r"\;", "+"] {
                for option in ["-exec", "-execdir", "-ok", "-okdir"] {
                    let command =
                        format!("{program} . -exec true {{}} {end} {option} ditto src/a/b top \\;");
                    add(
                        "find keeps its program across all exec clauses",
                        &[command.as_str()],
                        yes(""),
                    );
                }
            }
        }
        for word in ["C:tests", "D:x", "C:../x", r"C:..\x"] {
            rows.push((
                "Windows drive-relative words are denied",
                format!("python3 gen.py {word}"),
                None,
                WINDOWS_ROOT,
                yes(""),
            ));
        }
        rows.push((
            "the scan runs from a .git workdir",
            "python3 gen.py config".into(),
            Some(".git"),
            ROOT,
            yes(""),
        ));
        for workdir in [
            "/outside",
            "/work/repo2",
            "../outside",
            "~/work",
            "$HOME",
            "${OUT}/x",
        ] {
            rows.push((
                "a workdir outside the worktree",
                "python3 -c 1".into(),
                Some(workdir),
                ROOT,
                yes(""),
            ));
        }
        for workdir in ["", ".", "src", "/work/repo", "/work/repo/src"] {
            rows.push((
                "a workdir inside the worktree",
                "python3 -c 1".into(),
                Some(workdir),
                ROOT,
                Want::No,
            ));
        }
        // Windows joins mix separators with this synthetic Unix root, so the disk scan fails closed.
        rows.push((
            "a git glob below a folder",
            "python3 gen.py src/.g*/config".into(),
            None,
            ROOT,
            if cfg!(windows) {
                yes("contains a path `src/.g*/config` that is not known to be inside the worktree")
            } else {
                Want::No
            },
        ));

        let mut failures = Vec::new();
        for (group, command, workdir, root, want) in rows {
            let got = risk(&command, workdir, root);
            check(
                &mut failures,
                format!("{group}: {command} in {workdir:?}"),
                got,
                &want,
            );
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn the_runner_scan_finds_words_it_cannot_check() {
        // (group, program, words, folder, root, expected)
        type Row = (
            &'static str,
            &'static str,
            Vec<String>,
            Option<&'static str>,
            &'static str,
            Want,
        );
        let mut rows: Vec<Row> = Vec::new();
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        for word in [
            ".g*/config",
            ".gi?/hooks/pre-commit",
            ".gi[t]",
            ".G*",
            ".*",
            "/work/repo/.g*/x",
        ] {
            rows.push((
                "git globs protect the metadata",
                "pytest",
                words(&["pytest", word]),
                None,
                ROOT,
                yes("frozen .git"),
            ));
        }
        for word in [
            ".git",
            ".git/config",
            ".GIT/config",
            ".git./config",
            "--basetemp=.git/adlc-next",
            "/work/repo/.git/hooks/pre-commit",
        ] {
            rows.push((
                "git directory words are frozen",
                "pytest",
                words(&["pytest", word]),
                None,
                ROOT,
                yes(".git"),
            ));
        }
        for word in [
            "${1:-/tmp/o}",
            "${1:-../o}",
            "${@:-/tmp/o}",
            "${!x}",
            "${#}",
            "${1:-.git/hooks/pre-commit}",
            "CARGO_TARGET_DIR=${1:-/tmp/o}",
            // Named variables are not known paths.
            "$TMPDIR",
            "--target-dir=${TMPDIR:-/x}",
            "CARGO_TARGET_DIR=$TMPDIR",
            "prefix${OUT}suffix",
            "$_OUT",
        ] {
            rows.push((
                "parameter expansions outside plain positions",
                "cargo",
                words(&["cargo", "build", word]),
                None,
                ROOT,
                yes("variable"),
            ));
        }
        for word in ["$1", "$?", "${1}", "${123}", "${?}", "RUST_LOG=debug"] {
            rows.push((
                "plain positional parameters",
                "cargo",
                words(&["cargo", "test", word]),
                None,
                ROOT,
                Want::No,
            ));
        }
        for cwd in [".git", ".git/hooks", ".GIT", ".git.", "/work/repo/.git"] {
            rows.push((
                "runner folders check git before words",
                "pytest",
                words(&["pytest"]),
                Some(cwd),
                ROOT,
                yes(&format!("runs from the frozen .git directory `{cwd}`")),
            ));
        }
        for word in ["C:tests", "D:x", "C:../x", r"C:..\x"] {
            rows.push((
                "Windows drive-relative words are denied",
                "cargo",
                words(&["cargo", "build", word]),
                None,
                WINDOWS_ROOT,
                yes(""),
            ));
        }
        rows.push((
            "runner words share the expansion budget",
            "cargo",
            vec!["{a,b}".repeat(9); 3],
            None,
            ROOT,
            yes("limit"),
        ));

        let mut failures = Vec::new();
        for (group, program, words, cwd, root, want) in rows {
            let got = super::runner_risk(program, &words, cwd, root);
            check(
                &mut failures,
                format!("{group}: {words:?} in {cwd:?}"),
                got,
                &want,
            );
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn parameter_defaults_and_replacements_are_path_pieces() {
        for (word, values) in [
            ("${1:-/tmp/x}", vec!["/tmp/x"]),
            ("${X=/tmp/x}", vec!["/tmp/x"]),
            ("${X:=/tmp/x}", vec!["/tmp/x"]),
            ("${X:+/tmp/x}", vec!["/tmp/x"]),
            ("${X?/tmp/x}", vec!["/tmp/x"]),
            ("${X:-${Y:-/tmp/x}}", vec!["${Y:-/tmp/x}", "/tmp/x"]),
            ("${X/a//tmp/x}", vec!["/tmp/x"]),
            ("${X//a//tmp/x}", vec!["/tmp/x"]),
            ("${X/#a//tmp/x}", vec!["/tmp/x"]),
            ("${X/%a//tmp/x}", vec!["/tmp/x"]),
            ("${!X:-/tmp/x}", vec!["/tmp/x"]),
            ("${X[0]:-/tmp/x}", vec!["/tmp/x"]),
            ("${!X[0]:+/tmp/x}", vec!["/tmp/x"]),
        ] {
            let pieces = super::path_pieces(word);
            for value in values {
                assert!(pieces.contains(&value), "{word}: {pieces:?}");
            }
        }
        for word in ["${#x}", "${1}"] {
            assert_eq!(super::path_pieces(word), vec![word]);
        }
    }

    #[test]
    fn windows_paths_that_cannot_be_placed_are_risks() {
        use crate::normalise::short_names::{Lookup, with_model_disk};
        let root = r"C:\work\repo";
        let why = with_model_disk(
            |_| Lookup::Failed,
            || {
                let words = vec!["cargo".into(), "build".into(), "LOCKED~1/x".into()];
                super::runner_risk("cargo", &words, None, root)
            },
        )
        .expect("a short name that cannot be spelled is a risk");
        assert!(crate::normalise::unproven_place(&why), "{why}");
        let words = vec![
            "cargo".into(),
            "build".into(),
            "--target-dir".into(),
            r"\\localhost\C$\work\repo\x".into(),
        ];
        let why = super::runner_risk("cargo", &words, None, root).expect("a local share is a risk");
        assert!(!why.is_empty(), "{why}");
    }

    #[test]
    fn review_windows_rust_names_are_not_drive_paths() {
        for word in ["a::b", "x::y"] {
            let words = vec!["cargo".into(), "test".into(), word.into()];
            assert_eq!(
                super::runner_risk("cargo", &words, None, r"C:\work\repo"),
                None,
                "{word}"
            );
        }
        let words = vec!["cargo".into(), "build".into(), "D:x".into()];
        let why = super::runner_risk("cargo", &words, None, r"C:\work\repo").unwrap();
        assert!(why.contains("drive-relative"), "{why}");
        assert!(!why.contains("absolute path"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn runner_final_globs_check_outside_links_but_scans_do_not() {
        let (scratch, root) = scratch_root();
        std::os::unix::fs::symlink("../outside", scratch.path.join("out")).unwrap();
        for word in ["o*", "o?t", "[o]ut"] {
            let words = vec!["cargo".into(), "build".into(), word.into()];
            let why = super::runner_risk("cargo", &words, None, &root).expect(word);
            assert!(why.contains("not known to be inside"), "{word}: {why}");
            assert_eq!(risk(&format!("python3 gen.py {word}"), None, &root), None);
        }
        let words = vec!["cargo".into(), "build".into(), "t*".into()];
        assert_eq!(super::runner_risk("cargo", &words, None, &root), None);
    }

    #[test]
    fn runner_disk_work_is_shared_across_folders_and_commands() {
        use crate::decide::{Decision, StepContext, decide};
        use serde_json::json;

        let ctx = StepContext {
            harness: "opencode".into(),
            root: "/work/repo".into(),
            step: "build".into(),
            may_write: vec!["**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        let word = "{a,b}".repeat(9);
        assert_eq!(
            decide(
                &ctx,
                "bash",
                &json!({"command": format!("cargo test '{word}'")})
            ),
            Decision::Allow
        );
        for command in [
            format!("cd src; cargo test '{word}'"),
            format!("cargo test '{word}'; pytest '{word}'"),
        ] {
            let decision = decide(&ctx, "bash", &json!({"command": command}));
            let Decision::Deny { reason, .. } = decision else {
                panic!("budget restarted for {command}");
            };
            assert!(reason.contains("scan limit"), "{reason}");
        }
    }

    #[test]
    fn runner_words_check_paths_not_link_names() {
        let (_scratch, root) = scratch_root();
        for word in [
            "../x",
            "--manifest-path=../x/Cargo.toml",
            "/outside/t",
            "--basetemp=/tmp/t",
            "-o/outside/x",
            "-o../x",
            "~/t",
            "$HOME",
            "${HOME}",
            "$TMPDIR/t",
            "${OUT}/t",
            "CARGO_TARGET_DIR=/outside/t",
            "--out:../x",
            "{/outside,target}/x",
            "{.,.}./x",
        ] {
            let words = vec!["cargo".into(), "build".into(), word.into()];
            assert!(
                super::runner_risk("cargo", &words, None, &root).is_some(),
                "{word}"
            );
        }
        for word in [
            "--nocapture",
            "--mode=production",
            "Test/a..b",
            "HEAD..main",
            "https://registry.example.com",
            "target/x",
            "./...",
            "symlink",
            "ln",
            "link",
            "CDPATH",
            "CDPATH=sub",
            "/dev/null",
        ] {
            let program = if word == "./..." { "go" } else { "cargo" };
            let words = vec![program.into(), "test".into(), word.into()];
            assert_eq!(
                super::runner_risk(program, &words, None, &root),
                None,
                "{word}"
            );
        }
        let words = vec!["cargo".into(), "build".into(), format!("{root}/target")];
        assert_eq!(super::runner_risk("cargo", &words, None, &root), None);
        for cwd in ["/outside", "../outside", "$HOME", "~/work"] {
            assert!(super::runner_risk("cargo", &words, Some(cwd), &root).is_some());
        }
        for cwd in ["", ".", "target"] {
            assert_eq!(super::runner_risk("cargo", &words, Some(cwd), &root), None);
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("..", _scratch.path.join("up")).unwrap();
            let words = vec!["cargo".into(), "build".into(), "up/t".into()];
            assert!(super::runner_risk("cargo", &words, None, &root).is_some());
            assert!(super::runner_risk("cargo", &[], Some("up"), &root).is_some());
        }
    }

    #[test]
    fn go_package_wildcards_skip_only_the_exact_dots_segment_check() {
        let (scratch, root) = scratch_root();
        for root in [&*root, "/work/repo", "C:/work/repo"] {
            for word in ["./...", "./src/...", "./.../src", "--packages=./src/..."] {
                let words = vec!["go".into(), "test".into(), word.into()];
                assert_eq!(super::runner_risk("go", &words, None, root), None, "{word}");
                assert!(
                    super::runner_risk("cargo", &words, None, root).is_some(),
                    "{word}"
                );
            }
            for word in [
                "../...",
                "/outside/...",
                "./..../...",
                "./... /x",
                "$HOME/...",
                "~/...",
                "{../src,src}/...",
            ] {
                let words = vec!["go".into(), "test".into(), word.into()];
                assert!(
                    super::runner_risk("go", &words, None, root).is_some(),
                    "{word}"
                );
            }
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("..", scratch.path.join("up")).unwrap();
            std::os::unix::fs::symlink("..", scratch.path.join("...")).unwrap();
            for word in ["up/...", "./...", "*/...", "./.../src"] {
                let words = vec!["go".into(), "test".into(), word.into()];
                assert!(
                    super::runner_risk("go", &words, None, &root).is_some(),
                    "{word}"
                );
            }
        }
        #[cfg(not(unix))]
        let _ = scratch;
    }

    fn scratch_root() -> (Scratch, String) {
        let scratch = Scratch::temp("broad-unit");
        let canonical = scratch.path.canonicalize().unwrap();
        assert!(canonical.is_absolute());
        // Use shell spelling, without Windows' verbatim-path prefix or escapes.
        let root = canonical
            .to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/");
        (scratch, root)
    }

    #[test]
    fn cdpath_words_are_risks_even_in_quotes_and_wrappers() {
        let (_scratch, root) = scratch_root();
        for command in [
            "CDPATH=sub; cd src",
            "declare -x CDPATH=sub",
            "\"CDPATH=sub\"",
            "env CDPATH=. cd src",
            "export CDPATH=sub && cd src && make",
            "echo CDPATH",
            "CDPATH+=sub",
        ] {
            assert_eq!(
                risk(command, None, &root).as_deref(),
                Some("sets CDPATH, which can move cd"),
                "{command}"
            );
        }
        assert_eq!(risk("echo cdpath", None, &root), None);
        assert_eq!(risk("FOO=CDPATH", None, &root), None);
    }

    #[test]
    fn cd_redirects_are_checked_from_the_pre_change_folder() {
        let (scratch, root) = scratch_root();
        std::fs::create_dir(scratch.path.join("src")).unwrap();
        assert!(risk("cd src/a > ../evil && python3 gen.py", None, &root).is_some());
        assert_eq!(
            risk("cd src > src/log.txt && python3 gen.py", None, &root),
            None
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../outside", scratch.path.join("log")).unwrap();
            assert!(risk("cd src > log && python3 gen.py", None, &root).is_some());
            assert_eq!(
                risk("cd src > src/log && python3 gen.py", None, &root),
                None
            );
        }
    }

    #[test]
    fn urls_slash_operators_and_missing_recursive_globs_are_allowed() {
        let (scratch, root) = scratch_root();
        assert!(!scratch.path.join("src").exists());
        for command in [
            "python3 fetch.py https://example.com/a",
            "pip install git+https://github.com/x/y",
            "python3 -c \"x = 10 // 3\"",
            "npx prettier --write 'src/**/*.ts'",
            "awk '{print $1}' a.txt | python3 x.py",
            "{ ls; }",
        ] {
            assert_eq!(risk(command, None, &root), None, "{command}");
        }
        std::fs::create_dir_all(scratch.path.join("src/deep")).unwrap();
        std::fs::write(scratch.path.join("src/deep/a.ts"), "").unwrap();
        assert_eq!(
            risk("npx prettier --write 'src/**/*.ts'", None, &root),
            None
        );
    }

    #[test]
    fn plain_paths_and_shell_values_are_not_risks() {
        let (scratch, root) = scratch_root();
        std::fs::create_dir_all(scratch.path.join("src")).unwrap();
        std::fs::create_dir_all(scratch.path.join("a")).unwrap();
        for command in [
            "python3 -c 1",
            "npm test",
            "cargo build",
            "python3 gen.py /work/repo/src/out.rs",
            "python3 gen.py /work/repo",
            "npm test > /dev/null 2>&1",
            "python3 x.py > /dev/stdout 2> /dev/stderr",
            "git diff HEAD..main | python3 fmt.py",
            "awk '{print $1}' a.txt | python3 x.py",
            "python3 -c \"print('a/b')\"",
            "python3 x.py $?",
            "python3 x.py a..b",
            "eval \"$SCRIPT\"",
            "eval \"${SCRIPT}\"",
            "python3 gen.py $OUT",
            "python3 gen.py ${OUT}",
        ] {
            let command = command.replace("/work/repo", &root);
            assert_eq!(risk(&command, None, &root), None, "{command}");
        }
    }
}
