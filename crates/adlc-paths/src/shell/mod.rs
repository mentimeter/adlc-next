//! The files a shell command writes, for POSIX-like command lines.
//!
//! The parser is a filter, not a shell. It reads quotes and escapes, splits
//! the line into commands, and knows what a short list of programs does to
//! files. It answers [`ShellTargets::Unknown`] for anything else, so a command
//! it does not understand is never taken for harmless:
//!
//! - a program that is not on the lists, or that runs other commands (`eval`,
//!   `sh -c`, `xargs`, `source`);
//! - `$(…)`, backticks, parentheses and here-documents;
//! - a target the shell would expand (`$VAR`, `*`, `?`, `[`, `{`, a leading
//!   `~`);
//! - a quote that is never closed.
//!
//! A command that only reads, or that runs a test runner, has no targets.
//! What a program writes through its own code (the tests of `cargo test`) is
//! content and is not read. The one exception is `sed` without `-i`: a script
//! that has a `w` or `e` command is Unknown, because it can write a file or run
//! a command. Runner words and working folders are kept for visible path checks.

mod folder;
mod git;
mod git_fetch;
mod git_lone;
mod home;
mod inline;
mod lexer;
mod planning;
mod reads;
mod signing;
mod transfer;
mod worktree_add;

use crate::quote::shell_quote;
use crate::tools::Target;
pub use folder::{code_parts, could_form, line_folders};
use git::*;
pub(crate) use git_fetch::{fetch_refusal, git_fetch};
pub(crate) use git_lone::Lone;
use git_lone::{literal_word, lone_args};
pub(crate) use home::{UNRESOLVED, expand_home, mark_expansions};
pub(crate) use lexer::*;
use planning::*;
pub(crate) use reads::*;
pub(crate) use signing::*;
pub(crate) use transfer::*;
pub(crate) use worktree_add::{checked_workdir, separate_place, worktree_add};

/// What a command line writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellTargets {
    /// The command writes exactly these paths.
    Known(Vec<Target>),
    /// The core cannot tell what the command writes.
    Unknown { why: String },
}

/// A command line with its writes and the links it makes.
#[derive(Debug, Default)]
pub struct Line {
    pub commands: Vec<CommandWrites>,
    /// Concurrent commands can change the selected git worktree after inspection.
    pub(crate) protected_worktree_unknown: bool,
    /// Plain calls to unlisted programs. Set only when known writes are kept.
    pub(crate) unlisted: usize,
    /// Another part of the line cannot be read. Set only when known writes are kept.
    pub(crate) unread: bool,
}

/// One pathspec of `git checkout` or `git restore`.
#[derive(Debug, Clone)]
pub(crate) struct RestorePathspec {
    pub(crate) place: Target,
    /// The named revisions. Empty when git restores from the index.
    pub(crate) sources: Vec<String>,
    /// An operand that git reads as a revision only when it names one.
    pub(crate) maybe_source: Option<String>,
}

/// Writes from one simple command, including its redirects.
#[derive(Debug, Default)]
pub struct CommandWrites {
    pub targets: Vec<Target>,
    pub links: Vec<Link>,
    pub carried: Vec<Carried>,
    /// Visible paths of a runner whose own code may write files.
    pub(crate) runner: Option<Runner>,
    // Redirects are writes through a path, not transfer destinations.
    pub(crate) redirects: Vec<Target>,
    /// Places where git may restore a committed link, including descendants.
    pub(crate) restored: Vec<Target>,
    /// Restore places that need permission for every descendant.
    pub(crate) restored_below: Vec<Target>,
    /// The pathspecs of `git checkout` and `git restore`, as written, with the
    /// revisions that the files may come from.
    pub(crate) restore_pathspecs: Vec<RestorePathspec>,
    /// Branch switches and pathspec magic are not narrowed by the working folder.
    pub(crate) restores_worktree: bool,
    /// A protected-file scan cannot identify a different git worktree's root.
    pub(crate) protected_worktree_unknown: bool,
    /// Operands that may carry a folder's links to another place.
    pub(crate) sources: Vec<Target>,
    /// Folder sources whose hard-linked contents stay writable at the old name.
    pub(crate) hard_link_sources: Vec<Target>,
    /// Folders whose descendants may be overwritten or removed.
    pub(crate) subtrees: Vec<Target>,
    /// Possible operands on hosts that stop options at the first file.
    pub(crate) bsd_subtrees: Vec<Target>,
    /// Folders and git pathspec places whose descendants may be removed.
    pub(crate) removed: Vec<Target>,
    /// A plain `rm` or `rm -r` with literal operands and no redirect. The guard may allow
    /// it when git proves every operand is ignored build output.
    pub(crate) plain_removal: bool,
    /// Keep the public target list while checking files made inside a folder.
    flat_targets: Option<Vec<Target>>,
}

#[derive(Debug)]
pub(crate) struct Runner {
    pub program: String,
    pub words: Vec<String>,
    /// The same words, with quoted and escaped wildcards kept literal.
    pub glob_words: Vec<String>,
    /// The executable is not a written path; leading assignments still are checked.
    pub program_word: usize,
    /// An ANSI-C quoted segment contains an escape the path scanner cannot decode.
    pub ansi_escape: bool,
    /// A Cargo command that is not a known form which writes only its build output.
    pub cargo_may_edit: bool,
    pub folders: Directories,
}

/// An existing entry and each place a transfer may put it.
#[derive(Debug)]
pub struct Carried {
    pub source: Target,
    pub places: Vec<Target>,
}

#[derive(Debug)]
pub(crate) enum ReadError {
    Unknown(String),
    Link(String),
    Directory(String),
    LogicalDirectory(String),
    GitEnvironment,
}

impl From<String> for ReadError {
    fn from(why: String) -> Self {
        Self::Unknown(why)
    }
}

impl From<&str> for ReadError {
    fn from(why: &str) -> Self {
        Self::Unknown(why.into())
    }
}

/// A link and every place where its destination argument may put it.
#[derive(Debug)]
pub struct Link {
    /// Hard links do not change how later paths are followed.
    pub symbolic: bool,
    pub places: Vec<LinkPlace>,
    targets: Vec<Target>,
}

/// The source is read from the link's parent for a relative symlink.
#[derive(Debug)]
pub struct LinkPlace {
    pub path: Target,
    pub target: Target,
}

impl Line {
    /// The primary write targets, in command order.
    pub fn targets(&self) -> Vec<Target> {
        self.commands
            .iter()
            .flat_map(|cmd| {
                cmd.flat_targets
                    .as_ref()
                    .unwrap_or(&cmd.targets)
                    .iter()
                    .chain(cmd.links.iter().flat_map(|link| &link.targets))
            })
            .cloned()
            .collect()
    }
}

/// The write targets of `command`, run in `workdir` (the root when `None`).
pub fn targets(command: &str, workdir: Option<&str>) -> ShellTargets {
    targets_for_step(command, workdir, None)
}

#[derive(Clone, Copy)]
pub(crate) struct PullRequest {
    pub number: Option<u64>,
}

pub(crate) fn targets_for_step(
    command: &str,
    workdir: Option<&str>,
    pull_request: Option<PullRequest>,
) -> ShellTargets {
    match read_for_step(command, workdir, pull_request) {
        Ok(line) => ShellTargets::Known(line.targets()),
        Err(why) => ShellTargets::Unknown { why },
    }
}

/// Best-effort protection of the direct signing and certificate commands in
/// every step. Only an unreadable command falls back to reserved text markers.
pub fn reserved_signing(command: &str) -> bool {
    signing_denial_as(command, false).is_some()
}

/// The signing scan for OpenCode Code Mode code, which is JavaScript, not shell. The shell
/// reading runs over it, but JavaScript reuses shell syntax: `i=>({a})` reads as a process
/// substitution whose program the reader cannot read. So a hidden-code finding denies only
/// when the code also holds reserved text (contract section 8, "Code Mode code").
pub(crate) fn code_mode_signing_denial(code: &str) -> Option<SigningDenial> {
    match signing_denial(code) {
        Some(SigningDenial::HiddenCode) if !code_mode_reserved_text(code) => None,
        other => other,
    }
}

/// Text whose presence keeps a hidden-code finding in Code Mode code: the program and the
/// git config keys that the signing scan reads as signals, in key form. `include.` matches
/// `include.path`, not the JavaScript method `includes`.
const CODE_MODE_RESERVED_TEXT: &[&str] = &[
    "adlc-next",
    "__complete",
    "sshcommand",
    "defaultkeycommand",
    "credential.",
    "gpg.",
    "alias.",
    "include.",
    "includeif.",
];

/// Whether Code Mode code holds reserved text: a reserved marker of the signing scan, text of
/// [`CODE_MODE_RESERVED_TEXT`], or the word `approve` alone, in any letter case. `approved`
/// and `approver` are other words.
fn code_mode_reserved_text(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    let approve = lower.match_indices("approve").any(|(at, word)| {
        let word_byte = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
        !lower.as_bytes()[..at].last().is_some_and(word_byte)
            && !lower.as_bytes().get(at + word.len()).is_some_and(word_byte)
    });
    approve
        || signing_markers(code)
        || dashboard_markers(code)
        || update_markers(code)
        || hook_markers(code)
        || mcp_markers(code)
        || serve_markers(code)
        || CODE_MODE_RESERVED_TEXT
            .iter()
            .any(|text| lower.contains(text))
}

/// The agent verbs: the `adlc-next` commands that the agent runs for itself (contract 8,
/// "The Claude Code adapter").
pub const AGENT_VERBS: &[&str] = &["start", "next", "done", "answer", "status", "why", "rebase"];

/// The words of `command` when it is one simple command made of plain words and
/// single-quoted text only. Each character outside single quotes is a space, a tab, an ASCII
/// letter or digit, or one of `_./:,@%+=-`. Anything the shell could expand, redirect, chain
/// or skip, such as a comment or a line continuation, is `None`.
pub fn single_quoted_words(command: &str) -> Option<Vec<String>> {
    let mut skipped = false;
    let tokens = read_tokens(command, &mut skipped).ok()?;
    if skipped {
        return None;
    }
    tokens
        .into_iter()
        .map(|token| match token {
            Token::Word(word) if word.simple => Some(word.text),
            _ => None,
        })
        .collect()
}

/// An agent verb command, as [`agent_command`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommand {
    pub verb: &'static str,
    /// The values of the `--session` flags before the verb.
    pub sessions: Vec<String>,
}

/// The agent verb command of `command` when it is exactly
/// `adlc-next [--session <session>] [--run <id>] <verb> <word>…` with the words of
/// [`single_quoted_words`]. The flags may come in any order and more than once.
pub fn agent_command(command: &str) -> Option<AgentCommand> {
    let words = single_quoted_words(command)?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (verb, sessions) = agent_words(&words)?;
    Some(AgentCommand {
        verb,
        sessions: sessions.into_iter().map(str::to_string).collect(),
    })
}

/// The agent verb and the `--session` values of the words of one command:
/// `adlc-next`, then `--session <session>` and `--run <id>` pairs in any order, then an agent
/// verb. This is the one reader of that form, for [`agent_command`] and
/// [`agent_verb_pipeline`].
fn agent_words<'a>(words: &[&'a str]) -> Option<(&'static str, Vec<&'a str>)> {
    let (program, mut rest) = words.split_first()?;
    if *program != "adlc-next" {
        return None;
    }
    let mut sessions = Vec::new();
    while let [flag, value, more @ ..] = rest {
        match *flag {
            "--session" => sessions.push(*value),
            "--run" => {}
            _ => break,
        }
        rest = more;
    }
    let verb = AGENT_VERBS
        .iter()
        .copied()
        .find(|verb| rest.first() == Some(verb))?;
    Some((verb, sessions))
}

/// The agent verb of `command` when it is one literal agent verb command, optionally piped
/// into `head` or `tail` with only line or byte counts: `adlc-next [--run <id>] <verb>
/// <word>… [| head -n 20]`. It has no `--session`, no redirect, no expansion and no other
/// separator (contract 8, "Agent verbs in a command list").
pub fn agent_verb_pipeline(command: &str) -> Option<&'static str> {
    if command.contains(['`', '\\', '\0', '\r']) {
        return None;
    }
    let commands = tokenise(command).and_then(split_commands).ok()?;
    let (first, filters) = commands.split_first()?;
    // The verb command may copy one descriptor to another, such as `2>&1`. A copy to a
    // plain number writes no file.
    let descriptor_copy = |(kind, word): &(Redirect, Word)| {
        *kind == Redirect::Duplicate
            && word.plain
            && !word.text.is_empty()
            && word.text.bytes().all(|b| b.is_ascii_digit())
    };
    if first.before.is_some()
        || !first.redirects.iter().all(descriptor_copy)
        || filters.iter().any(|cmd| !cmd.redirects.is_empty())
        || filters.iter().any(|cmd| cmd.before != Some(Sep::Pipe))
        || commands
            .last()?
            .after
            .is_some_and(|sep| !matches!(sep, Sep::Semi | Sep::Newline))
        || commands
            .iter()
            .flat_map(|cmd| &cmd.words)
            .any(|word| word.literal().is_err() || word.assignment || word.backslash)
    {
        return None;
    }
    let words: Vec<&str> = first.words.iter().map(|word| word.text.as_str()).collect();
    if words
        .iter()
        .any(|word| *word == "--session" || word.starts_with("--session="))
    {
        return None;
    }
    let (verb, _) = agent_words(&words)?;
    filters
        .iter()
        .all(|cmd| output_filter(&cmd.words))
        .then_some(verb)
}

/// A filter that reads only the verb's output and no file: `head` or `tail` with only a
/// line or byte count, `jq` with a filter and its read-form options, or `grep` with one
/// pattern and options from a short list.
fn output_filter(words: &[Word]) -> bool {
    let count = |text: &str| {
        let digits = text.strip_prefix('+').unwrap_or(text);
        !digits.is_empty() && digits.len() <= 9 && digits.bytes().all(|b| b.is_ascii_digit())
    };
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let texts: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
    match program.text.as_str() {
        "jq" => return jq_operands(&texts) == Some(1),
        "grep" => return grep_stdin(&texts),
        "head" | "tail" => {}
        _ => return false,
    }
    let mut args = args.iter().map(|word| word.text.as_str());
    while let Some(arg) = args.next() {
        let ok = match arg {
            "-n" | "-c" | "--lines" | "--bytes" => args.next().is_some_and(count),
            _ => ["-n", "-c", "--lines=", "--bytes=", "-"]
                .iter()
                .any(|prefix| arg.strip_prefix(prefix).is_some_and(count)),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// A command of [`plain_pipelines`]: its quote-removed words, and whether it has a redirect.
pub type PlainCommand = (Vec<String>, bool);

/// The pipelines of a plain command line. `None` when the line can hide a command: a `$`,
/// a backtick, a backslash, parentheses, braces or `#` outside single quotes, a
/// here-document, a background job, a leading assignment, or text the reader cannot read.
/// Text inside single quotes is data.
pub fn plain_pipelines(command: &str) -> Option<Vec<Vec<PlainCommand>>> {
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match (quote, c) {
            (_, '\0' | '\r') => return None,
            (Some('\''), '\'') => quote = None,
            (Some('\''), _) => {}
            (Some(_), '$' | '`' | '\\') => return None,
            (Some(_), '"') => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '$' | '`' | '\\' | '(' | ')' | '{' | '}' | '#') => return None,
            (None, _) => {}
        }
    }
    if quote.is_some() || command.contains("<<") {
        return None;
    }
    let commands = tokenise(command).and_then(split_commands).ok()?;
    let mut pipelines: Vec<Vec<PlainCommand>> = Vec::new();
    for cmd in commands {
        if cmd.after == Some(Sep::Background) || cmd.words.iter().any(|word| word.assignment) {
            return None;
        }
        let redirect = !cmd.redirects.is_empty();
        let words = cmd.words.into_iter().map(|word| word.text).collect();
        match pipelines.last_mut() {
            Some(pipeline) if cmd.before == Some(Sep::Pipe) => pipeline.push((words, redirect)),
            _ => pipelines.push(vec![(words, redirect)]),
        }
    }
    Some(pipelines)
}

/// Whether every command list separator of `command` is `&&`, so a failed command stops
/// the parts after it. Pipes inside a part are fine.
pub(crate) fn and_list(command: &str) -> bool {
    tokenise(command).is_ok_and(|tokens| {
        tokens.iter().all(|token| match token {
            Token::Sep(sep) => matches!(sep, Sep::And | Sep::Pipe),
            _ => true,
        })
    })
}

/// The folder of a leading `cd <folder>` part, when the part is exactly `cd` and one
/// literal absolute folder, with no option, redirect or expansion. An absolute folder
/// does not read `CDPATH`.
pub(crate) fn cd_target(part: &str) -> Option<String> {
    if part.contains(['`', '\\']) {
        return None;
    }
    let commands = tokenise(part).and_then(split_commands).ok()?;
    let [command] = commands.as_slice() else {
        return None;
    };
    let [program, folder] = command.words.as_slice() else {
        return None;
    };
    (command.redirects.is_empty()
        && program.plain
        && program.text == "cd"
        && !folder.assignment
        && !folder.ansi_escape
        && folder
            .literal()
            .is_ok_and(|text| text.starts_with('/') || has_drive(text)))
    .then(|| folder.text.clone())
}

/// The folder of a leading `cd <folder> &&` and the text after the `&&`, when the
/// folder is one unquoted word of plain path characters and the rest is not empty.
/// The caller checks the folder with [`cd_target`] and reads the rest on its own.
pub(crate) fn leading_cd(command: &str) -> Option<(String, &str)> {
    let rest = command.trim_start_matches([' ', '\t']).strip_prefix("cd")?;
    let folder_at = rest.trim_start_matches([' ', '\t']);
    if folder_at.len() == rest.len() {
        return None;
    }
    let end = folder_at
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':')))
        .unwrap_or(folder_at.len());
    let (folder, after) = folder_at.split_at(end);
    let after = after
        .trim_start_matches([' ', '\t'])
        .strip_prefix("&&")?
        .trim_start_matches([' ', '\t']);
    if after.is_empty() {
        return None;
    }
    let folder = cd_target(&format!("cd {folder}"))?;
    Some((folder, after))
}

/// What the signing scan of a message finds (contract §8, "Message tools").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MessageSigning {
    /// No signing action.
    None,
    /// A command that would sign, write certificate refs or take a reserved action if a
    /// reader ran it.
    Action,
    /// A line too long to read.
    TooLong,
}

/// The most words of one message line with reserved markers that the scan reads.
const MESSAGE_LINE_WORDS: usize = 512;

/// The most readings that the message scan starts across the strings of one call.
pub(crate) const MESSAGE_STARTS: usize = 2048;

/// The most lines that the message scan reads together after a line with markers.
const MESSAGE_LINE_WINDOW: usize = 8;

/// The signing scan of message text. It looks for signing *actions*: commands that would
/// run if the person or session that receives the message ran them (contract §8, "Signing
/// actions in messages"). Words that only name a signing step, such as "approved", a ref
/// name or a folder named `adlc-next`, pass.
///
/// The text is read without invisible format characters, and with line continuations
/// joined. A backtick marks a code span, not a substitution. The reader reads:
///
/// - the whole text, each line and each code block, with backticks removed;
/// - each code span alone;
/// - from each line with reserved markers, `$(` or `<<`, that line with up to 7 lines
///   after it, joined by line breaks and by spaces;
/// - in a line with reserved markers, the words of each sentence from every word to the
///   sentence's end, as written, with backslashes as `/`, and joined as the shell joins
///   words. So prose, quotes and code around a command do not hide it.
///
/// A parse error alone is not an action, since prose is often not shell. A command that
/// writes a file under `refs/adlc` or `packed-refs` is one, and so is a request to a
/// harness reply endpoint, also percent-encoded. `starts` counts the readings across all
/// strings of one call; past [`MESSAGE_STARTS`], the text is too long to read.
pub(crate) fn message_signing(text: &str, starts: &mut usize) -> MessageSigning {
    // An invisible character may join two words or split them, so read it both ways.
    let removed: String = text.chars().filter(|c| !format_character(*c)).collect();
    let mut texts = Vec::new();
    for visible in [removed.clone(), text.replace(format_character, " ")] {
        if reply_markers(&percent_decoded(&visible).to_ascii_lowercase()) {
            return MessageSigning::Action;
        }
        let joined = join_continuations(&visible, &["\\\r\n", "\\\n", "^\r\n", "^\n"]);
        // A PowerShell continuation is a backtick at the end of a line, which can also
        // close a code span. So read the text both ways.
        if joined.contains("`\n") || joined.contains("`\r\n") {
            texts.push(join_continuations(&joined, &["`\r\n", "`\n"]));
        }
        texts.push(joined);
        if removed == text {
            break;
        }
    }
    for text in &texts {
        let found = message_text(text, starts);
        if found != MessageSigning::None {
            return found;
        }
    }
    MessageSigning::None
}

fn message_text(text: &str, starts: &mut usize) -> MessageSigning {
    if message_action(&text.replace('`', " ")) {
        return MessageSigning::Action;
    }
    // A fenced code block is code: read it whole.
    for (index, block) in text.split("```").enumerate() {
        if index % 2 == 1 {
            let code = block.split_once('\n').map_or("", |(_, code)| code);
            if message_action(code) {
                return MessageSigning::Action;
            }
        }
    }
    let lines: Vec<&str> = text.split(['\n', '\r']).collect();
    for (index, line) in lines.iter().enumerate() {
        let flat = line.replace('`', " ");
        for piece in line.split('`').chain([flat.as_str()]) {
            let piece = message_line(piece);
            if !piece.is_empty() && message_action(piece) {
                return MessageSigning::Action;
            }
        }
        let flat = message_line(&flat);
        let marked = signing_markers(flat)
            || update_markers(flat)
            || flat.to_ascii_lowercase().contains("packed-refs")
            || message_reserved_words(flat);
        // A command can span lines, as a substitution or a here-document does.
        if marked || line.contains("$(") || line.contains("<<") {
            // A line break inside a substitution reads as a separator, so read the lines
            // joined by spaces too.
            for end in index + 2..=(index + MESSAGE_LINE_WINDOW).min(lines.len()) {
                let window = &lines[index..end];
                // A long window costs as much as many short readings.
                let words: usize = window
                    .iter()
                    .map(|line| line.split_whitespace().count())
                    .sum();
                if words > MESSAGE_LINE_WORDS {
                    // A substitution or a here-document could hide a command past the
                    // limit, so such a line is too long to read.
                    if line.contains("$(") || line.contains("<<") {
                        return MessageSigning::TooLong;
                    }
                    break;
                }
                *starts += 2 + words / 16;
                if *starts > MESSAGE_STARTS {
                    return MessageSigning::TooLong;
                }
                if [window.join("\n"), window.join(" ")]
                    .iter()
                    .any(|text| message_window_action(&text.replace('`', " ")))
                {
                    return MessageSigning::Action;
                }
            }
        }
        if !marked {
            continue;
        }
        if flat.split_whitespace().count() > MESSAGE_LINE_WORDS {
            return MessageSigning::TooLong;
        }
        // A word that the shell would expand is not a program name here.
        let literal = |word: &str| !word.contains(['$', '*', '?', '[']);
        for sentence in message_sentences(flat) {
            for words in &sentence {
                for start in 0..words.len() {
                    if !literal(&words[start]) {
                        continue;
                    }
                    *starts += 1;
                    if *starts > MESSAGE_STARTS {
                        return MessageSigning::TooLong;
                    }
                    if message_action(&words[start..].join(" ")) {
                        return MessageSigning::Action;
                    }
                }
            }
        }
    }
    MessageSigning::None
}

/// Characters that a reader does not see, such as a zero-width space (Unicode category
/// Cf). A model that reads the text may still type the command without them.
fn format_character(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
        | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}

/// `text` with `%XX` escapes decoded, as a URL reader does.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(at + 1).and_then(|b| hex(*b)),
                bytes.get(at + 2).and_then(|b| hex(*b)),
            )
        {
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `text` with each of `continuations`, a mark and a line break, read as a space.
fn join_continuations(text: &str, continuations: &[&str]) -> String {
    continuations
        .iter()
        .fold(text.to_string(), |text, mark| text.replace(mark, " "))
}

/// Reserved `adlc-next` verbs that the shell reader marks only in shell commands. In a
/// message, `adlc-next grant` or `adlc-next confirm` is an action too.
const MESSAGE_RESERVED_VERBS: &[&str] = &[
    "grant",
    "confirm",
    "reopen",
    "archive",
    "delegate",
    "countersign",
];

/// Whether `text` holds the program word and a verb of [`MESSAGE_RESERVED_VERBS`].
fn message_reserved_words(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("adlc-next")
        && MESSAGE_RESERVED_VERBS
            .iter()
            .any(|verb| lower.contains(verb))
}

/// A reading of lines together. The reader cannot parse every substitution or
/// here-document that spans lines. So a window with `$(` or `<<` that the reader cannot
/// parse, and that holds reserved markers, is an action.
fn message_window_action(text: &str) -> bool {
    message_action(text)
        || ((text.contains("$(") || text.contains("<<"))
            && matches!(
                signing_denial_as(text, false),
                Some(SigningDenial::ParseError)
            ))
}

/// Whether the reader finds a signing action in one candidate of [`message_signing`].
fn message_action(text: &str) -> bool {
    signing_denial_as(text, false)
        .is_some_and(|denial| !matches!(denial, SigningDenial::ParseError))
        || reserved_verb_command(text)
        || match targets(text, None) {
            ShellTargets::Known(targets) => targets.iter().any(|target| {
                let path = target.raw.to_ascii_lowercase().replace('\\', "/");
                path.contains("refs/adlc") || path.ends_with("packed-refs")
            }),
            ShellTargets::Unknown { .. } => false,
        }
}

/// `adlc-next [--run <id>] [--session <id>] <verb>` with a verb of
/// [`MESSAGE_RESERVED_VERBS`] as the first words of `text`.
fn reserved_verb_command(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let Some((first, mut rest)) = words.split_first() else {
        return false;
    };
    let name = first
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(first)
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if name != "adlc-next" {
        return false;
    }
    while let [flag, _, more @ ..] = rest
        && matches!(*flag, "--run" | "--session")
    {
        rest = more;
    }
    rest.first()
        .is_some_and(|verb| MESSAGE_RESERVED_VERBS.contains(&verb.to_ascii_lowercase().as_str()))
}

/// A message line without the leading marks of a list, a quote, a heading or a prompt.
fn message_line(line: &str) -> &str {
    let mut line = line.trim();
    loop {
        let before = line.len();
        line = line
            .trim_start_matches(['>', '-', '*', '+', '#', '$', '%', '•'])
            .trim_start();
        let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
        if digits.len() < line.len()
            && let Some(rest) = digits.strip_prefix(['.', ')'])
        {
            line = rest.trim_start();
        }
        if line.len() == before {
            return line;
        }
    }
}

/// The words of a message word as the shell would join them: without quotes,
/// backslashes, backticks and `$`, and split at the punctuation of prose and code around a
/// command, such as `(`, `,`, `:` and `=`.
fn message_words(word: &str) -> impl Iterator<Item = String> + '_ {
    word.split(|c: char| "(){}[]<>,:;=|&".contains(c))
        .map(|part| {
            part.chars()
                .filter(|c| !matches!(c, '\'' | '"' | '\\' | '`' | '$'))
                .collect::<String>()
                .trim_start_matches(['*', '_'])
                .trim_end_matches(['.', '!', '?', '*', '_'])
                .to_string()
        })
        .filter(|part| !part.is_empty())
}

/// The sentences of a message line, each in three spellings: as written, as written with
/// each backslash read as `/` (a Windows path), and as [`message_words`] joins them.
///
/// A sentence ends after a word that ends with `.`, `!` or `?`, holds a letter or a
/// digit, and comes before a word that starts with a capital letter. A reading also ends
/// after a word that ends with `,` or `:`, where prose goes on.
fn message_sentences(line: &str) -> Vec<[Vec<String>; 3]> {
    let raw: Vec<&str> = line.split_whitespace().collect();
    let mut sentences = vec![<[Vec<String>; 3]>::default()];
    for (index, word) in raw.iter().enumerate() {
        let [written, slashed, joined] = sentences.last_mut().expect("never empty");
        written.push(word.to_string());
        slashed.push(word.replace('\\', "/"));
        joined.extend(message_words(word));
        let end = word.trim_end_matches(['\'', '"', ')', ']', '}', '*', '_', '`']);
        let next_capital = raw
            .get(index + 1)
            .and_then(|next| {
                next.trim_start_matches(['\'', '"', '(', '*', '_', '`'])
                    .chars()
                    .next()
            })
            .is_some_and(char::is_uppercase);
        let sentence_end = end.ends_with(['.', '!', '?'])
            && end.chars().any(char::is_alphanumeric)
            && next_capital;
        if sentence_end || end.ends_with([',', ':']) {
            sentences.push(Default::default());
        }
    }
    sentences.retain(|[written, ..]| !written.is_empty());
    sentences
}

/// The words of a single literal command, without shell quoting or operators.
pub fn literal_words(command: &str) -> Option<Vec<String>> {
    simple_runner(command).map(|runner| runner.words)
}

/// Find a setting as an unquoted shell word, including in literal wrapper scripts.
pub fn mentions_setting(command: &str, key: &str) -> bool {
    fn mentions(command: &str, key: &str, depth: usize) -> bool {
        if command.to_ascii_lowercase().contains(key) {
            return true;
        }
        depth < 4
            && tokenise(command).is_ok_and(|tokens| {
                tokens.into_iter().any(|token| match token {
                    Token::Word(word) => {
                        word.text.eq_ignore_ascii_case(key)
                            || (word.text.contains(char::is_whitespace)
                                && mentions(&word.text, key, depth + 1))
                    }
                    _ => false,
                })
            })
    }
    mentions(command, key, 0)
}

pub(crate) enum SigningDenial {
    Eval,
    Grant,
    LaunchPath,
    GrantVerb,
    ArchiveVerb,
    DelegateVerb,
    CountersignVerb,
    RepinVerb,
    ReopenVerb,
    RemoteAnswerVerb,
    Command,
    Stop,
    Update,
    Completion,
    McpServer,
    ServeVerb,
    HookCommand,
    HookCopy,
    UnreadProgram,
    VariableVerb,
    ParseError,
    GitEnvironment,
    HiddenCode,
    TooDeep,
    ProgramConfig,
}

/// Program names use the same spelling on case-insensitive hosts and Windows.
fn program_key(word: &Word) -> Option<String> {
    word.literal().ok()?;
    if word.text == "." {
        return Some(".".into());
    }
    let mut name = word
        .text
        .rsplit(['/', '\\'])
        .next()?
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    for extension in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        if let Some(base) = name.strip_suffix(extension) {
            name = base.to_string();
            break;
        }
    }
    Some(name)
}

/// Text that names a harness endpoint or client method which answers a form
/// or a permission request, such as the chat approval prompt (issue 276). A
/// synthetic session message counts too: OpenChamber delivers inline and later
/// form answers that way.
fn reply_markers(text: &str) -> bool {
    let after = |start: &str, end: &str| {
        text.match_indices(start)
            .any(|(at, _)| text[at + start.len()..].contains(end))
    };
    after("/form/", "/reply")
        || after("/permission/", "/reply")
        || after("/session/", "/synthetic")
        || text.contains("form.reply")
        || text.contains("permission.reply")
        || text.contains("session.synthetic")
}

// Keep token boundaries across argv punctuation and simple string joins. Do not
// split path words: a checkout folder named adlc-next is not a program marker.
fn stop_markers(text: &str) -> bool {
    let joined: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let mut program = false;
    let mut stop = false;
    for word in
        joined.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '\\'))
    {
        program |= matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        );
        stop |= word == "stop";
    }
    program && stop
}

// An interactive dashboard can stop a run. Inline code in another language is
// opaque, so a dashboard mention there is reserved even with snapshot flags.
// Parsed shell commands can prove `--once` or `--json`.
fn dashboard_markers(text: &str) -> bool {
    let joined: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let mut program = false;
    let mut dashboard = false;
    for word in
        joined.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '\\'))
    {
        program |= matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        );
        dashboard |= matches!(word, "dashboard" | "dash");
    }
    program && dashboard
}

// `adlc-next update` replaces the core. Only the owner updates it: on the core's confirmation page or in
// their terminal. Text that names the program and `update` is reserved where the arguments cannot be read.
/// Inline code that names the `adlc-next` program and the word `mcp`.
fn mcp_markers(text: &str) -> bool {
    let joined: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let mut program = false;
    let mut mcp = false;
    for word in
        joined.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '\\'))
    {
        program |= matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        );
        mcp |= word == "mcp";
    }
    program && mcp
}

/// Inline code that names the `adlc-next` program and the word `serve`.
fn serve_markers(text: &str) -> bool {
    let joined: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let mut program = false;
    let mut serve = false;
    for word in
        joined.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '\\'))
    {
        program |= matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        );
        serve |= word == "serve";
    }
    program && serve
}

/// Inline code that names the `adlc-next` program and the word `hook`.
fn hook_markers(text: &str) -> bool {
    let joined: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let mut program = false;
    let mut hook = false;
    for word in
        joined.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '\\'))
    {
        program |= matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        );
        hook |= word == "hook";
    }
    program && hook
}

fn update_markers(text: &str) -> bool {
    let joined: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let mut program = false;
    let mut update = false;
    for word in
        joined.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '\\'))
    {
        program |= matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        );
        update |= word == "update";
    }
    program && update
}

/// The events of `adlc-next hook` that only Claude Code's hooks name. `stop` is a hook event too, but
/// it is a common word, so it counts only right after `hook`.
const HOOK_EVENTS: [&str; 3] = ["session-start", "pre-tool-use", "post-tool-use"];

/// Whether literal arguments name a reserved `adlc-next` verb or a hook event anywhere. Used when
/// the program name is not literal: the name can expand to several words, so the verb has no fixed
/// place. `approve` has its own check. `stop` and `dashboard` are common words for other programs,
/// such as `"$DOCKER" compose stop`, and the core stops a run only from a terminal.
fn names_reserved_verb(args: &[Word]) -> bool {
    let has = |wanted: &[&str]| {
        args.iter()
            .filter_map(|word| word.literal().ok())
            .any(|text| wanted.contains(&text))
    };
    has(&[
        "hook",
        "mcp",
        "update",
        "grant",
        "archive",
        "reopen",
        "repin",
        "__complete",
    ]) || has(&HOOK_EVENTS)
        || has(&["answer"])
            && args
                .iter()
                .filter_map(|word| word.literal().ok())
                .any(|text| text == "--remote" || text.starts_with("--remote="))
}

/// Whether a program other than `adlc-next` is called as the adapter's hook is: a code runner
/// given a hook event, as `node hook.mjs post-tool-use` is, or a program whose first verb is
/// `hook` with an event, as a renamed copy of the core is. A copy that names its event in its own
/// file is not seen (contract §8, "Owner questions under Claude Code").
fn hook_event_call(name: &str, args: &[Word]) -> bool {
    if code_runner(name).is_some() {
        return args
            .iter()
            .filter_map(|word| word.literal().ok())
            .any(|text| HOOK_EVENTS.contains(&text));
    }
    let mut verb = args;
    while verb
        .first()
        .is_some_and(|word| matches!(word.literal(), Ok("--session" | "--run")))
        && verb.len() >= 2
    {
        verb = &verb[2..];
    }
    matches!(verb, [first, event, ..]
        if first.literal() == Ok("hook")
            && event
                .literal()
                .is_ok_and(|text| HOOK_EVENTS.contains(&text) || text == "stop"))
}

/// Arguments that name the core's Rust package, its repository or its npm package. A package manager
/// that installs one of them can replace the installed core.
fn names_core_package(args: &[Word]) -> bool {
    args.iter().any(|word| {
        let text = word.text.to_ascii_lowercase();
        let text = text.trim_end_matches('/');
        text == "adlc-core"
            || text.ends_with("/adlc-core")
            || text.contains("adlc-next")
            || text.contains("@mentimeter/adlc")
    })
}

/// Whether a command updates the installed core, or names an update where the guard cannot read it. The
/// core checks this for every agent shell call, with or without an open run.
pub fn core_update_denial(command: &str) -> Option<CoreUpdateDenial> {
    let (_, state) = signing_read(command, true);
    let markers = update_markers(command);
    if state.update || pty_update(command) {
        Some(CoreUpdateDenial::Update)
    } else if state.unknown_verb
        || markers && (state.parse_error || state.too_deep || state.hidden_code)
    {
        Some(CoreUpdateDenial::Unreadable)
    } else {
        None
    }
}

/// A program that gives another program a terminal, in a command that names `update`. A terminal is what
/// `adlc-next update` asks for to prove a person, and the core may run under another name or a variable.
fn pty_update(command: &str) -> bool {
    let named = command
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '\'' | '"' | '`')
        })
        .any(|word| word == "update");
    // The program of each command segment, past assignments and plain wrappers.
    let pty = command
        .split([';', '|', '&', '\n', '(', ')', '`'])
        .filter_map(|segment| {
            segment
                .split_whitespace()
                .map(|word| word.trim_matches(|c| c == '\'' || c == '"'))
                .find(|word| {
                    !word.contains('=')
                        && !word.starts_with('-')
                        && !matches!(
                            *word,
                            "sudo"
                                | "env"
                                | "nohup"
                                | "exec"
                                | "command"
                                | "nice"
                                | "setsid"
                                | "time"
                        )
                })
        })
        .any(|program| {
            matches!(
                program.rsplit('/').next().unwrap_or(program),
                "script"
                    | "unbuffer"
                    | "expect"
                    | "empty"
                    | "socat"
                    | "tmux"
                    | "screen"
                    | "dtach"
                    | "abduco"
                    | "ttyd"
                    | "zpty"
                    | "faketty"
            )
        });
    // Inline code can open a terminal too, such as Python's `pty` module.
    let inline = [
        "import pty",
        "pty.spawn",
        "pty.fork",
        "openpty",
        "forkpty",
        "node-pty",
        "IO.popen",
        "PTY.spawn",
    ]
    .iter()
    .any(|marker| command.contains(marker));
    named && (pty || inline)
}

/// Why [`core_update_denial`] denies a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreUpdateDenial {
    /// The command updates the core.
    Update,
    /// The command may update the core, and the guard cannot read it.
    Unreadable,
}

pub(crate) fn signing_markers(text: &str) -> bool {
    fn contains(text: &str) -> bool {
        (text.contains("adlc-next") && text.contains("approve"))
            // A remote answer is the owner's, as an approval is (contract §8).
            || (text.contains("adlc-next") && text.contains("answer") && text.contains("--remote"))
            || reply_markers(text)
            || [
                "refs/adlc",
                "commit-tree",
                "update-ref",
                "symbolic-ref",
                "fast-import",
            ]
            .iter()
            .any(|marker| text.contains(marker))
    }
    let lower = text.to_ascii_lowercase();
    stop_markers(text)
        || contains(&lower)
        || contains(
            &lower
                .chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, '\'' | '"' | '`' | '+' | ',' | '\\'))
                .collect::<String>(),
        )
}

#[cfg(test)]
mod stop_marker_tests {
    use super::stop_markers;

    #[test]
    fn markers_keep_word_boundaries_without_requiring_adjacent_arguments() {
        for text in [
            "subprocess.run([\"adlc-next\",\"stop\"])",
            "os.system(\"adlc-next\" + \" stop\")",
            "os.system(\"adlc-next --run T stop\")",
            "os.system(\"adlc-next.exe stop\")",
            "$(which adlc-next) stop",
            "`which adlc-next` stop",
        ] {
            assert!(stop_markers(text), "{text}");
        }
        for text in [
            "cd /x/adlc-next && cargo test --test stop -- --nocapture $(echo)",
            "cd /x/adlc-next && git commit -m \"$(echo stopped)\"",
            "adlc-next nonstop",
            "adlc-next stopped",
            "not-adlc-next stop",
            "\"$DOCKER\" compose stop web",
            "$PG_CTL stop -D data",
        ] {
            assert!(!stop_markers(text), "{text}");
        }
    }
}

enum Names {
    Some(std::collections::BTreeSet<String>),
    All,
}

impl Default for Names {
    fn default() -> Self {
        Self::Some(std::collections::BTreeSet::new())
    }
}

impl Names {
    fn inherit(&mut self, other: &Self) {
        match other {
            Self::All => *self = Self::All,
            Self::Some(names) => {
                for name in names {
                    self.add(name);
                }
            }
        }
    }

    fn git_config(&self) -> bool {
        match self {
            Self::All => true,
            Self::Some(names) => names.iter().any(|name| {
                let name = name.to_ascii_uppercase();
                [
                    "GIT_CONFIG_COUNT",
                    "GIT_CONFIG_PARAMETERS",
                    "GIT_CONFIG",
                    "GIT_CONFIG_GLOBAL",
                    "GIT_CONFIG_SYSTEM",
                ]
                .contains(&name.as_str())
                    || name.starts_with("GIT_CONFIG_KEY_")
                    || name.starts_with("GIT_CONFIG_VALUE_")
            }),
        }
    }

    fn add(&mut self, name: &str) {
        if let Self::Some(names) = self {
            names.insert(name.to_string());
        }
    }

    fn operand(&mut self, word: &Word) {
        let name = word
            .text
            .split('=')
            .next()
            .unwrap_or("")
            .trim_end_matches('+');
        if word.dollar || word.glob || !assignment_name(name) {
            *self = Self::All;
        } else {
            self.add(name);
        }
    }

    fn used_by(&self, word: &Word) -> bool {
        if word.literal().is_ok() {
            return false;
        }
        let Self::Some(names) = self else { return true };
        word.text.split('$').skip(1).any(|part| {
            let part = part
                .strip_prefix('{')
                .unwrap_or(part)
                .trim_start_matches('!');
            let name: String = part
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '*' | '?'))
                .collect();
            names.contains(&name)
        })
    }
}

/// Collect visible assignments conservatively, without expanding their values.
fn assigned_names(commands: &[Command]) -> Names {
    assigned_names_at(commands, 0)
}

fn assigned_names_at(commands: &[Command], depth: usize) -> Names {
    if depth > 8 {
        return Names::All;
    }
    let mut names = Names::default();
    for cmd in commands {
        let mut words = cmd.words.as_slice();
        loop {
            let rest = skip_assignments(words);
            for word in &words[..words.len() - rest.len()] {
                names.operand(word);
            }
            words = rest;
            let prefix = signing_prefix_len(words);
            if prefix == 0 {
                break;
            }
            words = &words[prefix..];
        }
        let Some(first) = words.first() else { continue };
        let Some(name) = program_key(first) else {
            continue;
        };
        let args = &words[1..];
        match name.as_str() {
            "env" | "sudo" | "command" | "exec" | "nice" | "timeout" | "nohup" | "stdbuf"
            | "arch" | "caffeinate" => {
                let wrapped = wrapped_program(&name, args);
                for word in args[..args.len() - wrapped.len()]
                    .iter()
                    .filter(|word| word.text.contains('='))
                {
                    names.operand(word);
                }
                let nested = Command {
                    words: wrapped.to_vec(),
                    ..Command::default()
                };
                // Wrappers consume at least their executable, so this walk
                // cannot recurse without making progress.
                names.inherit(&assigned_names_at(&[nested], depth + 1));
            }
            "export" | "declare" | "typeset" | "local" | "readonly" | "read" => {
                if name == "read" && args.is_empty() {
                    names.add("REPLY");
                }
                for word in args.iter().filter(|w| !w.text.starts_with('-')) {
                    names.operand(word);
                }
            }
            "printf" => {
                for (i, word) in args.iter().enumerate() {
                    if word.text == "-v" {
                        if let Some(name) = args.get(i + 1) {
                            names.operand(name);
                        }
                    } else if let Some(name) = word.text.strip_prefix("-v") {
                        names.operand(&Word {
                            text: name.into(),
                            ..word.clone()
                        });
                    }
                }
            }
            "for" => {
                if let Some(word) = args.first() {
                    names.operand(word);
                }
            }
            "mapfile" | "readarray" => {
                if let Some(word) = args.last().filter(|w| !w.text.starts_with('-')) {
                    names.operand(word);
                } else {
                    names.add("MAPFILE");
                }
            }
            "getopts" => {
                if let Some(word) = args.get(1) {
                    names.operand(word);
                }
            }
            "set" if !args.is_empty() => {
                for name in ["1", "2", "3", "4", "5", "6", "7", "8", "9", "@", "*"] {
                    names.add(name);
                }
            }
            _ => {}
        }
    }
    names
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeRunner {
    Shell,
    PowerShell,
    Cmd,
    Python,
    JavaScript,
    Deno,
    Expression,
    Php,
    Awk,
    /// Tcl shells read a script file or standard input; they have no inline flag.
    Tcl,
}

const CODE_RUNNERS: &[(&str, CodeRunner)] = &[
    ("sh", CodeRunner::Shell),
    ("bash", CodeRunner::Shell),
    ("zsh", CodeRunner::Shell),
    ("dash", CodeRunner::Shell),
    ("ksh", CodeRunner::Shell),
    ("mksh", CodeRunner::Shell),
    ("yash", CodeRunner::Shell),
    ("ash", CodeRunner::Shell),
    ("fish", CodeRunner::Shell),
    ("csh", CodeRunner::Shell),
    ("tcsh", CodeRunner::Shell),
    ("pwsh", CodeRunner::PowerShell),
    ("powershell", CodeRunner::PowerShell),
    ("cmd", CodeRunner::Cmd),
    ("node", CodeRunner::JavaScript),
    ("nodejs", CodeRunner::JavaScript),
    ("bun", CodeRunner::JavaScript),
    ("deno", CodeRunner::Deno),
    ("perl", CodeRunner::Expression),
    ("ruby", CodeRunner::Expression),
    ("lua", CodeRunner::Expression),
    ("luajit", CodeRunner::Expression),
    ("osascript", CodeRunner::Expression),
    ("php", CodeRunner::Php),
    ("tclsh", CodeRunner::Tcl),
    ("wish", CodeRunner::Tcl),
    ("jimsh", CodeRunner::Tcl),
    ("julia", CodeRunner::Expression),
    ("irb", CodeRunner::Expression),
    ("awk", CodeRunner::Awk),
    ("gawk", CodeRunner::Awk),
    ("mawk", CodeRunner::Awk),
    ("nawk", CodeRunner::Awk),
];

fn code_runner(name: &str) -> Option<CodeRunner> {
    if name.starts_with("python") || name.starts_with("pypy") || name == "py" {
        return Some(CodeRunner::Python);
    }
    listed_runner(runner_base(name))
}

fn listed_runner(name: &str) -> Option<CodeRunner> {
    CODE_RUNNERS
        .iter()
        .find(|(program, _)| *program == name)
        .map(|(_, kind)| *kind)
}

/// A runner name without a version suffix: `bash5`, `ruby3.2` and `zsh-5.9`
/// name `bash`, `ruby` and `zsh`. Other names stay as they are.
fn runner_base(name: &str) -> &str {
    if name.starts_with("python") || name.starts_with("pypy") || listed_runner(name).is_some() {
        return name;
    }
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if base.len() == name.len() || !name[base.len()..].starts_with(|c: char| c.is_ascii_digit()) {
        return name;
    }
    let base = base.strip_suffix(['-', '_']).unwrap_or(base);
    if listed_runner(base).is_some() {
        base
    } else {
        name
    }
}

/// The name of the first interpreter in `command` that runs inline code, such as
/// `python3` in `python3 -c '…'`. Shells and cmd do not count: their code is shell code,
/// which the guard reads. The guard does not read other inline code for the files it
/// writes (contract section 8, "Inline interpreter writes").
pub(crate) fn inline_interpreter(command: &str) -> Option<String> {
    let commands = tokenise(command).and_then(split_commands).ok()?;
    commands.iter().find_map(|cmd| {
        let words = skip_assignments(&cmd.words);
        let (first, args) = words.split_first()?;
        let name = normalized_program_name(program_name(first).ok()?).to_string();
        let kind = code_runner(&name)?;
        if matches!(
            kind,
            CodeRunner::Shell | CodeRunner::Cmd | CodeRunner::PowerShell
        ) {
            return None;
        }
        let (code, encoded) = inline_code(&name, kind, args);
        (!code.is_empty() || encoded).then_some(name)
    })
}

/// Inline code words, including code attached to a short flag. The boolean
/// denotes encoded PowerShell code, whose contents the guard cannot read.
fn inline_code(name: &str, kind: CodeRunner, args: &[Word]) -> (Vec<Word>, bool) {
    if kind == CodeRunner::Shell {
        return (shell_code(name, args), false);
    }
    let mut code = Vec::new();
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        let lower = text.to_ascii_lowercase();
        // Deno options may stand between `eval` and its code. Every operand
        // after `eval` is read as code.
        if kind == CodeRunner::Deno && text == "eval" {
            code.extend(
                args[i + 1..]
                    .iter()
                    .filter(|word| !word.text.starts_with('-'))
                    .cloned(),
            );
            break;
        }
        if text == "--" || kind == CodeRunner::Python && text == "-m" {
            break;
        }
        let option = if kind == CodeRunner::PowerShell {
            lower.as_str()
        } else {
            text
        };
        if runner_valued_options(name, kind).contains(&option) {
            i += 2;
            continue;
        }
        if kind == CodeRunner::PowerShell && ["-f", "-file"].contains(&lower.as_str()) {
            break;
        }
        if !(matches!(kind, CodeRunner::Awk | CodeRunner::Deno)
            || text.starts_with('-')
            || kind == CodeRunner::Shell && text.starts_with('+')
            || kind == CodeRunner::Cmd && text.starts_with('/'))
        {
            if name == "powershell" {
                let mut command = word.clone();
                command.text = args[i..]
                    .iter()
                    .map(|word| word.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                command.dollar |= args[i..].iter().any(|word| word.dollar);
                command.glob |= args[i..].iter().any(|word| word.glob);
                code.push(command);
            }
            break;
        }
        if kind == CodeRunner::PowerShell
            && ["-encodedcommand", "-e", "-ec", "-enc"].contains(&lower.as_str())
        {
            return (code, true);
        }
        let next = match kind {
            CodeRunner::Shell => {
                text == "--command"
                    || text.starts_with('-') && !text.starts_with("--") && text.contains('c')
            }
            CodeRunner::PowerShell => ["-c", "-command"].contains(&lower.as_str()),
            CodeRunner::Cmd => ["/c", "/k"].contains(&lower.as_str()),
            CodeRunner::JavaScript => ["-e", "--eval", "-p", "--print"].contains(&text),
            CodeRunner::Expression => name == "julia" && ["--eval", "--print"].contains(&text),
            _ => false,
        };
        if next {
            if let Some(value) = args.get(i + 1) {
                code.push(value.clone());
            }
            i += 2;
            if kind != CodeRunner::Expression {
                break;
            }
            continue;
        }
        let flag = match kind {
            CodeRunner::Python => Some(&['c'][..]),
            CodeRunner::Expression => Some(&['e', 'E'][..]),
            CodeRunner::Php => Some(&['r'][..]),
            CodeRunner::JavaScript => Some(&['e', 'p'][..]),
            _ => None,
        };
        if text.starts_with('-')
            && !text.starts_with("--")
            && let Some((at, letter)) = text.char_indices().skip(1).find(|(_, letter)| {
                runner_valued_options(name, kind)
                    .iter()
                    .any(|option| option.len() == 2 && option.ends_with(*letter))
                    || name == "perl" && matches!(letter, 'M' | 'm')
                    || flag.is_some_and(|flags| flags.contains(letter))
            })
            && !flag.is_some_and(|flags| flags.contains(&letter))
        {
            i += if at + letter.len_utf8() == text.len()
                && !(name == "perl" && matches!(letter, 'M' | 'm'))
            {
                2
            } else {
                1
            };
            continue;
        }
        if let Some(flags) = flag
            && text.starts_with('-')
            && !text.starts_with("--")
            && let Some((at, c)) = text.char_indices().skip(1).find(|(_, c)| flags.contains(c))
        {
            let tail = &text[at + c.len_utf8()..];
            if tail.is_empty() {
                if let Some(value) = args.get(i + 1) {
                    code.push(value.clone());
                }
                i += 2;
            } else {
                code.push(Word {
                    text: tail.into(),
                    ..word.clone()
                });
                i += 1;
            }
            if kind != CodeRunner::Expression {
                break;
            }
            continue;
        }
        if (kind == CodeRunner::JavaScript || name == "julia")
            && let Some((key, value)) = text.split_once('=')
            && ["--eval", "--print"].contains(&key)
        {
            code.push(Word {
                text: value.into(),
                ..word.clone()
            });
            if kind != CodeRunner::Expression {
                break;
            }
            i += 1;
            continue;
        }
        if kind == CodeRunner::Awk {
            if ["-f", "--file"].contains(&text)
                || text.starts_with("-f")
                || text.starts_with("--file=")
            {
                break;
            }
            if ["-F", "-v"].contains(&text) {
                i += 2;
                continue;
            }
            if !text.starts_with('-') {
                code.push(word.clone());
                break;
            }
        }
        if kind == CodeRunner::Deno && !text.starts_with('-') {
            break;
        }
        i += 1;
    }
    (code, false)
}

/// Code that a shell runs from its arguments.
///
/// A POSIX shell's `-c` is a flag: the code is the first operand after all
/// options, so `bash -c -e CODE` and `bash -co pipefail CODE` run `CODE`. The csh
/// family reads the word right after `-c`. Both words are read. Fish `-c`, `-C`,
/// `--command` and `--init-command` take their code as a value.
fn shell_code(name: &str, args: &[Word]) -> Vec<Word> {
    let fish = name.starts_with("fish");
    let valued = runner_valued_options(name, CodeRunner::Shell);
    let mut code = Vec::new();
    let mut command = false;
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        if text == "--" || text == "-" {
            if command && let Some(value) = args.get(i + 1) {
                code.push(value.clone());
            }
            break;
        }
        if !text.starts_with(['-', '+']) {
            if command {
                code.push(word.clone());
            }
            break;
        }
        if text.starts_with("--") {
            let (key, value) = text
                .split_once('=')
                .map_or((text, None), |(key, value)| (key, Some(value)));
            if key == "--command" || fish && key == "--init-command" {
                match value {
                    Some(value) => code.push(Word {
                        text: value.into(),
                        ..word.clone()
                    }),
                    None => {
                        code.extend(args.get(i + 1).cloned());
                        i += 1;
                    }
                }
            } else if value.is_none() && valued.contains(&key) {
                i += 1;
            }
            i += 1;
            continue;
        }
        let mut used = 1;
        for (at, letter) in text.char_indices().skip(1) {
            let tail = &text[at + letter.len_utf8()..];
            if fish && matches!(letter, 'c' | 'C') {
                if tail.is_empty() {
                    code.extend(args.get(i + used).cloned());
                    used += 1;
                } else {
                    code.push(Word {
                        text: tail.into(),
                        ..word.clone()
                    });
                }
                break;
            }
            if letter == 'c' && text.starts_with('-') {
                command = true;
                code.extend(args.get(i + used).cloned());
            } else if valued
                .iter()
                .any(|option| option.len() == 2 && option.ends_with(letter))
            {
                if tail.is_empty() {
                    used += 1;
                }
                break;
            }
        }
        i += used;
    }
    code
}

fn runner_valued_options(name: &str, kind: CodeRunner) -> &'static [&'static str] {
    match kind {
        CodeRunner::Shell => &["-o", "+o", "-O", "+O", "--rcfile", "--init-file"],
        CodeRunner::Python => &["-W", "-X", "--check-hash-based-pycs"],
        CodeRunner::JavaScript => &[
            "-r",
            "--require",
            "--import",
            "--loader",
            "--experimental-loader",
            "--input-type",
            "--conditions",
            "-C",
        ],
        CodeRunner::Expression => match name {
            "lua" | "luajit" => &["-I", "-l"],
            "ruby" | "irb" => &["-I", "-r"],
            "julia" => &[
                "-t",
                "--threads",
                "-p",
                "--procs",
                "-L",
                "--load",
                "-J",
                "--sysimage",
                "-C",
                "--cpu-target",
                "-H",
                "--home",
            ],
            "perl" => &["-I"],
            _ => &[],
        },
        CodeRunner::Php => &[
            "-c",
            "--php-ini",
            "-d",
            "--define",
            "-z",
            "--zend-extension",
        ],
        CodeRunner::Awk => &["-F", "-v"],
        CodeRunner::PowerShell => &[
            "-executionpolicy",
            "-inputformat",
            "-outputformat",
            "-workingdirectory",
            "-configurationname",
        ],
        _ => &[],
    }
}

/// The number of words occupied by an option, including a grouped value.
fn runner_option_span(name: &str, kind: CodeRunner, text: &str) -> usize {
    let valued = runner_valued_options(name, kind);
    let lower = text.to_ascii_lowercase();
    let option = if kind == CodeRunner::PowerShell {
        lower.as_str()
    } else {
        text
    };
    if valued.contains(&option) {
        return 2;
    }
    if text.starts_with(['-', '+']) && !text.starts_with("--") {
        for (at, letter) in text.char_indices().skip(1) {
            if name == "perl" && matches!(letter, 'M' | 'm') {
                return 1;
            }
            if valued
                .iter()
                .any(|option| option.len() == 2 && option.ends_with(letter))
            {
                return if at + letter.len_utf8() == text.len() {
                    2
                } else {
                    1
                };
            }
        }
    }
    1
}

fn stdin_code(name: &str, kind: CodeRunner, args: &[Word]) -> bool {
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        if ["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"].contains(&text) {
            return true;
        }
        if text == "--" {
            i += 1;
            break;
        }
        let lower = text.to_ascii_lowercase();
        if matches!(kind, CodeRunner::Awk | CodeRunner::Php)
            && (text.starts_with("-f") && text.len() > 2 || text.starts_with("--file="))
        {
            return text
                .strip_prefix("-f")
                .or_else(|| text.strip_prefix("--file="))
                .is_some_and(|file| {
                    ["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"].contains(&file)
                });
        }
        let file = match kind {
            CodeRunner::Awk => ["-f", "--file"].contains(&text),
            CodeRunner::Php => ["-f", "--file"].contains(&text),
            CodeRunner::PowerShell => ["-f", "-file"].contains(&lower.as_str()),
            _ => false,
        };
        if file {
            return args.get(i + 1).is_some_and(|word| {
                ["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"].contains(&word.text.as_str())
            });
        }
        let span = runner_option_span(name, kind, text);
        if span > 1 {
            i += span;
            continue;
        }
        if !(text.starts_with(['-', '+']) || kind == CodeRunner::Cmd && text.starts_with('/')) {
            return false;
        }
        if kind == CodeRunner::Shell && short_flag(text, 's') {
            return true;
        }
        i += 1;
    }
    args.get(i).is_none_or(|word| {
        ["-", "/dev/stdin", "/dev/fd/0", "/proc/self/fd/0"].contains(&word.text.as_str())
    })
}

const HIDDEN_WORD: &str = "$__ADLC_HIDDEN_CODE";
const HEREDOC_WORD: &str = "__ADLC_HEREDOC";
const GROUP_START: &str = "__ADLC_GROUP_START";
const PIPE_GROUP: &str = "__ADLC_PIPE_GROUP";
const GROUP_END: &str = "__ADLC_GROUP_END";
const PROCESS_PATH: &str = "__ADLC_PROCESS_PATH";

/// An opaque view of syntax the file-target parser deliberately rejects.
/// Substitutions stay opaque words, not command text or options. Heredoc bodies
/// stay opaque reads on their own command. Group markers retain stdin scope.
/// This view is only for refusals, never to infer file writes or execute a command.
/// The command text inside each `$(…)` and backtick substitution of `text`, outer ones first.
/// `None` when a quote or a substitution does not close.
fn substitution_texts(text: &str) -> Option<Vec<String>> {
    fn close(chars: &[char], mut at: usize, quote: char) -> Option<usize> {
        while at < chars.len() {
            if chars[at] == quote {
                return Some(at);
            }
            if chars[at] == '\\' && quote != '\'' {
                at += 1;
            }
            at += 1;
        }
        None
    }
    let chars: Vec<_> = text.chars().collect();
    let mut found = Vec::new();
    let mut double = false;
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 2,
            '\'' if !double => at = close(&chars, at + 1, '\'')? + 1,
            '"' => {
                double = !double;
                at += 1;
            }
            '`' => {
                let end = close(&chars, at + 1, '`')?;
                found.push(chars[at + 1..end].iter().collect());
                at = end + 1;
            }
            '$' if chars.get(at + 1) == Some(&'(') => {
                let start = at + 2;
                let mut level = 1;
                at = start;
                while level > 0 {
                    match *chars.get(at)? {
                        '\\' => at += 1,
                        quote @ ('\'' | '"' | '`') => at = close(&chars, at + 1, quote)?,
                        '(' => level += 1,
                        ')' => level -= 1,
                        _ => {}
                    }
                    at += 1;
                }
                found.push(chars[start..at - 1].iter().collect());
            }
            _ => at += 1,
        }
    }
    Some(found)
}

fn unreadable_code(text: &str) -> Option<Vec<Command>> {
    let (view, _) = opaque_view(text)?;
    tokenise(&view).and_then(split_commands).ok()
}

/// The opaque commands of `command` when its reserved text is only data in here-document
/// bodies (contract section 8, "Hidden code, heredocs and nesting"). All of these must
/// hold, or the result is `None`:
///
/// - the line is one command with at least one here-document. Its delimiter is `NAME`,
///   `'NAME'` or `"NAME"`, so this reading and bash end the body at the same line;
/// - outside the bodies, the line has no reserved text, no `$(…)`, no backtick, no process
///   substitution, no `#`, no internal `__ADLC_` word and only printable ASCII, tabs and
///   newlines;
/// - each body has a quoted delimiter, such as `<<'EOF'`, or holds no `$`, backtick or
///   backslash, so the shell expands nothing in it;
/// - each here-document goes to a plain `cat` or `tee` that writes only data files, as
///   [`data_receiver`] checks;
/// - the command is not in a pipe, so no output reaches another program.
fn heredoc_data_commands(command: &str) -> Option<Vec<Command>> {
    let (view, bodies) = opaque_view(command)?;
    // The view without the here-document marks that `opaque_view` inserted. A `#` may start
    // a comment that bash skips but `opaque_view` does not, and a typed internal word could
    // pose as an inserted mark. Both deny.
    let outside = view.replace(&format!(" <<< '{HEREDOC_WORD}' "), " ");
    // `opaque_view` ends a delimiter at any Unicode white space, and bash only at a space, a
    // tab or a newline. Outside the bodies, only printable ASCII, tabs and newlines qualify.
    // bash compares a delimiter line with its `\r`, and `opaque_view` without it.
    if command.contains('\r')
        || outside.contains('#')
        || outside.contains("__ADLC_")
        || command.contains("__ADLC_")
        || !outside
            .chars()
            .all(|c| matches!(c, ' '..='~' | '\t' | '\n'))
    {
        return None;
    }
    if bodies.is_empty()
        || view.contains(HIDDEN_WORD)
        || view.contains(PROCESS_PATH)
        || signing_markers(&view)
        || dashboard_markers(&view)
        || update_markers(&view)
        || hook_markers(&view)
        || mcp_markers(&view)
        || serve_markers(&view)
        || stop_markers(&view)
        || reply_markers(&view)
        || bodies
            .iter()
            .any(|body| !body.plain || !body.quoted && body.text.contains(['$', '`', '\\']))
    {
        return None;
    }
    let commands = tokenise(&view).and_then(split_commands).ok()?;
    // The data command is the only command on the line. So no group, arithmetic, loop,
    // function or alias on the line can change what it runs or where its input goes.
    if commands.len() != 1 {
        return None;
    }
    let receivers = commands
        .iter()
        .filter(|cmd| {
            cmd.redirects
                .iter()
                .any(|(kind, word)| *kind == Redirect::Read && word.text == HEREDOC_WORD)
        })
        .count();
    let data_only = commands.iter().all(|cmd| {
        let piped = [cmd.before, cmd.after]
            .iter()
            .any(|sep| matches!(sep, Some(Sep::Pipe)));
        let receives = cmd
            .redirects
            .iter()
            .any(|(kind, word)| *kind == Redirect::Read && word.text == HEREDOC_WORD);
        !piped && (!receives || data_receiver(cmd))
    });
    (receivers == 1 && bodies.len() == 1 && data_only).then_some(commands)
}

/// Whether `cmd` is a plain `cat` or `tee` that writes a here-document body only to data
/// files: names that end in `.md` or `.txt`, with no path part that starts with `.`, or
/// `/dev/null`, and at least one such file. Tools run `.json` files and dot folders, such
/// as hook settings. Its words and redirect targets are literal, and `tee` takes no option
/// but `-a` or `--append`.
fn data_receiver(cmd: &Command) -> bool {
    let literal = |word: &Word| !word.assignment && !word.ansi_escape && word.literal().is_ok();
    let data_file = |name: &str| {
        let lower = name.to_ascii_lowercase();
        let base = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
        lower
            .split(['/', '\\'])
            .all(|part| part.is_empty() || !part.starts_with('.'))
            && [".md", ".txt"]
                .iter()
                .any(|ext| base.len() > ext.len() && base.ends_with(ext))
    };
    let target = |word: &Word| word.plain && (word.text == "/dev/null" || data_file(&word.text));
    let Some((program, args)) = cmd.words.split_first() else {
        return false;
    };
    if !program.plain
        || !matches!(program.text.as_str(), "cat" | "tee")
        || !cmd.words.iter().all(literal)
        || !cmd.redirects.iter().all(|(_, word)| literal(word))
    {
        return false;
    }
    let redirects = cmd.redirects.iter().all(|(kind, word)| match kind {
        Redirect::Read => true,
        Redirect::Write => target(word),
        Redirect::Duplicate => {
            word.text == "-"
                || (!word.text.is_empty() && word.text.bytes().all(|b| b.is_ascii_digit()))
                || target(word)
        }
    });
    let operands = program.text != "tee"
        || args.iter().all(|word| {
            matches!(word.text.as_str(), "-a" | "--append")
                || (!word.text.starts_with('-') && target(word))
        });
    // The body must land in a notes file. Text sent only to the screen or to `/dev/null`
    // has no reason to name reserved words, and may reach a reader of the output.
    let file = |word: &Word| word.plain && data_file(&word.text);
    let writes_file =
        cmd.redirects.iter().any(|(kind, word)| {
            matches!(kind, Redirect::Write | Redirect::Duplicate) && file(word)
        }) || (program.text == "tee" && args.iter().any(file));
    redirects && operands && writes_file
}

/// A here-document body and how its delimiter was written.
struct HereBody {
    /// A quote or backslash in the delimiter, such as `<<'EOF'`. The shell then expands
    /// nothing in the body.
    quoted: bool,
    /// The delimiter is `NAME`, `'NAME'` or `"NAME"`, with only ASCII letters, digits and
    /// `_`.
    plain: bool,
    text: String,
}

/// The opaque view of `text` that [`unreadable_code`] reads, and the here-document
/// bodies that the view leaves out, in order.
fn opaque_view(text: &str) -> Option<(String, Vec<HereBody>)> {
    fn quoted_end(chars: &[char], start: usize, quote: char) -> Option<usize> {
        let mut i = start;
        while i < chars.len() {
            if chars[i] == quote {
                return Some(i + 1);
            }
            if chars[i] == '\\' && quote != '\'' {
                i += 1;
            }
            i += 1;
        }
        None
    }
    fn substitution_end(chars: &[char], start: usize) -> Option<usize> {
        let mut i = start;
        let mut depth = 1;
        while i < chars.len() {
            match chars[i] {
                '\\' => i += 2,
                quote @ ('\'' | '"' | '`') => i = quoted_end(chars, i + 1, quote)?,
                '(' => {
                    depth += 1;
                    i += 1;
                }
                ')' => {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => i += 1,
            }
        }
        None
    }
    let chars: Vec<_> = text.chars().collect();
    let mut view = String::new();
    let mut i = 0;
    let mut double = false;
    let mut heredocs = Vec::new();
    let mut bodies = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            view.push(c);
            i += 1;
            view.push(*chars.get(i)?);
            i += 1;
            continue;
        }
        if c == '\'' && !double {
            let end = quoted_end(&chars, i + 1, '\'')?;
            view.extend(&chars[i..end]);
            i = end;
            continue;
        }
        if c == '"' {
            double = !double;
            view.push(c);
            i += 1;
            continue;
        }
        if c == '$' && chars.get(i + 1) == Some(&'(') {
            i = substitution_end(&chars, i + 2)?;
            view.push_str(HIDDEN_WORD);
            continue;
        }
        if c == '`' {
            i = quoted_end(&chars, i + 1, '`')?;
            view.push_str(HIDDEN_WORD);
            continue;
        }
        if double {
            view.push(c);
            i += 1;
            continue;
        }
        if matches!(c, '<' | '>') && chars.get(i + 1) == Some(&'(') {
            view.push_str(&format!(" {PROCESS_PATH} ; {PIPE_GROUP} ; "));
            i += 2;
            continue;
        }
        if c == '(' {
            view.push_str(&format!(" {GROUP_START} ; "));
            i += 1;
            continue;
        }
        if c == ')' {
            view.push_str(&format!(" ; {GROUP_END} ; "));
            i += 1;
            continue;
        }
        if c == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            view.push_str("<<<");
            i += 3;
            continue;
        }
        if c == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            i += 2;
            let tabs = chars.get(i) == Some(&'-');
            if tabs {
                i += 1;
            }
            while chars.get(i).is_some_and(|c| matches!(c, ' ' | '\t')) {
                i += 1;
            }
            let start = i;
            while chars
                .get(i)
                .is_some_and(|c| !c.is_whitespace() && !matches!(c, '|' | '&' | ';' | '<' | '>'))
            {
                i += 1;
            }
            if start == i {
                return None;
            }
            let delimiter: String = chars[start..i]
                .iter()
                .filter(|c| !matches!(c, '\'' | '"' | '\\'))
                .collect();
            let quoted = delimiter.chars().count() != i - start;
            // Only `NAME`, `'NAME'` and `"NAME"` are read the same way here and by bash.
            // Any other spelling, such as `$'EOF'` or `'E\OF'`, is not plain.
            let raw: String = chars[start..i].iter().collect();
            let name = raw
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
                .or_else(|| {
                    raw.strip_prefix('"')
                        .and_then(|rest| rest.strip_suffix('"'))
                })
                .unwrap_or(&raw);
            let plain = name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            heredocs.push((delimiter, tabs, quoted, plain));
            view.push_str(&format!(" <<< '{HEREDOC_WORD}' "));
            continue;
        }
        view.push(c);
        i += 1;
        if c == '\n' {
            for (delimiter, tabs, quoted, plain) in heredocs.drain(..) {
                let mut body = String::new();
                while i < chars.len() {
                    let start = i;
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                    let line: String = chars[start..i].iter().collect();
                    if i < chars.len() {
                        i += 1;
                    }
                    let line = line.trim_end_matches('\r');
                    if (if tabs {
                        line.trim_start_matches('\t')
                    } else {
                        line
                    }) == delimiter
                    {
                        break;
                    }
                    body.push_str(line);
                    body.push('\n');
                }
                bodies.push(HereBody {
                    quoted,
                    plain,
                    text: body,
                });
            }
        }
    }
    Some((view, bodies))
}

/// Whether a setting name appears only as data in a small set of shell commands.
/// This lifts only the extra setting-name match; the normal tool guard must still
/// decide the call, including its runner, workdir, repair and link checks. This
/// is not a proof that the commands cannot have side effects.
pub fn names_setting_only_as_data(command: &str) -> bool {
    if command.contains(['$', '`', '<', '>', '\0', '\r']) {
        return false;
    }
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    !commands.is_empty()
        && commands.iter().all(|cmd| {
            if !cmd.redirects.is_empty()
                || cmd
                    .words
                    .iter()
                    .any(|word| word.assignment || word.literal().is_err())
            {
                return false;
            }
            let Some(first) = cmd.words.first() else {
                return false;
            };
            let Ok(name) = program_name(first) else {
                return false;
            };
            if READ_ONLY.contains(&name) {
                return true;
            }
            if name == "gh" {
                return gh_list_query(&cmd.words[1..]);
            }
            if name != "git"
                || cmd
                    .words
                    .get(1)
                    .is_none_or(|word| !GIT_READ_ONLY.contains(&word.text.as_str()))
            {
                return false;
            }
            // Git has options that run programs as well as options that write.
            // Do not lift the setting-name guard for any option we cannot prove
            // is data. Bare subcommands and operands remain eligible.
            cmd.words[2..]
                .iter()
                .all(|word| !word.text.starts_with('-'))
        })
}

/// `gh issue list` or `gh pr list` with only search, filter and output
/// options, each with a literal value. Any other option, such as `--web`, and
/// any operand give `false`.
fn gh_list_query(args: &[Word]) -> bool {
    let [group, command, rest @ ..] = args else {
        return false;
    };
    if !matches!(group.text.as_str(), "issue" | "pr") || command.text != "list" {
        return false;
    }
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let (option, inline) = word
            .text
            .split_once('=')
            .filter(|(option, _)| option.starts_with("--"))
            .map_or((word.text.as_str(), false), |(option, _)| (option, true));
        if !matches!(
            option,
            "--search"
                | "-S"
                | "--state"
                | "-s"
                | "--limit"
                | "-L"
                | "--label"
                | "-l"
                | "--author"
                | "-A"
                | "--assignee"
                | "-a"
                | "--json"
                | "--jq"
                | "-q"
                | "--repo"
                | "-R"
        ) {
            return false;
        }
        if !inline && words.next().is_none() {
            return false;
        }
    }
    true
}

/// Planning may inspect files and run the read forms of [`planning_command_reads`]. It may
/// not use a runner or an assignment other than a locale or terminal variable.
/// Git reads and redirects still pass the normal target checks.
pub(crate) fn read_only_programs(command: &str) -> bool {
    read_only_programs_with(command, None, None, false)
}

/// [`read_only_programs`] for a planning step: `tee` may write the folder `scratchpad`,
/// and with `leading_cd` the line may start with `cd FOLDER &&`. FOLDER, like the folder of
/// `git -C`, is a literal relative folder inside the repository `root`. With a `root`, it
/// must also be a real folder on disk, and neither it nor a folder above it may hold a
/// repository of its own (contract section 8, "Planning steps").
pub(crate) fn read_only_programs_with(
    command: &str,
    scratchpad: Option<&str>,
    root: Option<&str>,
    leading_cd: bool,
) -> bool {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    // After a leading `cd`, a `git -C` folder would be read from the new folder, not the root
    // that the check uses. So the later commands get no `-C` folder.
    let moved = leading_cd && commands.first().is_some_and(|cmd| cd_inside(cmd, root));
    commands.iter().enumerate().all(|(index, cmd)| {
        (moved && index == 0) || planning_command_reads(&cmd.words, scratchpad, root, moved)
    })
}

/// A `git -C` folder that stays in the repository: literal, relative, without a `..` part,
/// a drive or a home path. With a `root`, the folder must also pass [`folder_in_repository`].
fn inside_folder(word: &Word, root: Option<&str>) -> bool {
    word.literal().is_ok()
        && !word.ansi_escape
        && !word.text.starts_with(['/', '\\', '~', '-'])
        && !has_drive(&word.text)
        && !word.text.split(['/', '\\']).any(|part| part == "..")
        && root.is_none_or(|root| folder_in_repository(root, &word.text))
}

fn planning_git_read(words: &[Word], root: Option<&str>, moved: bool) -> bool {
    if words.iter().any(|word| word.literal().is_err()) {
        return false;
    }
    let mut i = 1;
    // A second folder would be read from the first, and the check reads each from the root.
    let mut folders = 0;
    while let Some(word) = words.get(i) {
        match word.text.as_str() {
            "-P" | "--no-pager" | "--no-optional-locks" => i += 1,
            "-c" if words.get(i + 1).is_some_and(|setting| {
                !setting.ansi_escape && display_git_config(&setting.text)
            }) =>
            {
                i += 2;
            }
            "-C" if words.get(i + 1).is_some_and(|dir| {
                matches!(dir.text.as_str(), "" | ".")
                    || (!moved && folders == 0 && inside_folder(dir, root))
            }) =>
            {
                folders += usize::from(!matches!(words[i + 1].text.as_str(), "" | "."));
                i += 2;
            }
            _ => break,
        }
    }
    let args = &words[i..];
    if git_version(args) {
        return true;
    }
    let Some(sub) = args.first().map(|word| word.text.as_str()) else {
        return false;
    };
    if sub == "stash" {
        return args
            .get(1)
            .is_some_and(|word| matches!(word.text.as_str(), "list" | "show"))
            && matches!(git_stash(&args[1..]), Ok(None));
    }
    if !(GIT_READ_ONLY.contains(&sub)
        || git_listing(sub, &args[1..])
        || (sub == "worktree" && args.get(1).is_some_and(|word| word.text == "list")))
    {
        return false;
    }
    !git_read_unsafe_options(args)
}

/// Options on a Git read that can run a helper or write output.
fn git_read_unsafe_options(args: &[Word]) -> bool {
    let Some(sub) = args.first().map(|word| word.text.as_str()) else {
        return false;
    };
    for (index, word) in args[1..].iter().enumerate() {
        let text = match word.literal() {
            Ok(text) if !word.ansi_escape => text,
            _ => return true,
        };
        // An earlier option might consume `--` as its value. Stop only when
        // every preceding option is known not to take a value.
        if text == "--"
            && (index == 0
                || (sub == "grep"
                    && args[1..=index]
                        .iter()
                        .all(|word| matches!(word.text.as_str(), "-n" | "--line-number"))))
        {
            break;
        }
        if (matches!(sub, "log" | "show" | "rev-list") && git_signature_format(text, false))
            || (sub == "for-each-ref"
                && (git_signature_format(text, true) || git_signature_sort(text)))
        {
            return true;
        }
        if let Some(option) = text.strip_prefix("--") {
            let name = option.split('=').next().unwrap_or(option);
            if !name.is_empty()
                && (["ext-diff", "textconv", "show-signature", "help", "output"]
                    .iter()
                    .any(|full| full.starts_with(name))
                    || (sub == "grep" && "open-files-in-pager".starts_with(name)))
            {
                return true;
            }
        } else if sub == "grep" && text.starts_with('-') && text.contains('O') {
            return true;
        }
    }
    false
}

/// Signature fields in Git's pretty and ref formats can run a verifier.
/// An escaped `%%` is literal and does not start a placeholder.
fn git_signature_format(text: &str, ref_format: bool) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'%' {
            at += 1;
            continue;
        }
        if bytes.get(at + 1) == Some(&b'%') {
            at += 2;
            continue;
        }
        let mut next = at + 1;
        if !ref_format && matches!(bytes.get(next), Some(b'+' | b'-' | b' ')) {
            next += 1;
        }
        if !ref_format && bytes.get(next) == Some(&b'G') {
            return true;
        }
        if ref_format && bytes.get(next) == Some(&b'(') && git_signature_field(&text[next + 1..]) {
            return true;
        }
        // An unrecognized placeholder can overlap the next `%`.
        at += 1;
    }
    false
}

/// A `for-each-ref` sort key also evaluates a field, without format parentheses.
fn git_signature_sort(text: &str) -> bool {
    let value = text
        .strip_prefix("--")
        .and_then(|option| option.split_once('='))
        .filter(|(name, _)| !name.is_empty() && "sort".starts_with(name))
        .map_or(text, |(_, value)| value);
    let value = value.trim_start_matches('-');
    let value = value
        .strip_prefix("version:")
        .or_else(|| value.strip_prefix("v:"))
        .unwrap_or(value);
    git_signature_field(value)
}

fn git_signature_field(text: &str) -> bool {
    let text = text.strip_prefix('*').unwrap_or(text);
    text == "signature" || text.starts_with("signature:") || text.starts_with("signature)")
}

/// A `git -c` setting whose key only changes how git shows its output.
///
/// This is an allow-list. Git has many keys that make it run a program, such as
/// `core.pager`, `gpg.program`, `diff.<driver>.textconv` and `alias.*`, and new
/// git versions add more. A deny-list would miss the next one; an unknown key
/// here stays unknown, so steps that allow only reads refuse it. The listed keys
/// select colours, quoting and date or decoration formats. Git reads them as
/// plain values and runs nothing for them. Git compares keys without case.
fn display_git_config(setting: &str) -> bool {
    let key = setting
        .split_once('=')
        .map_or(setting, |(key, _)| key)
        .to_ascii_lowercase();
    let readable = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !key.split('.').any(str::is_empty);
    readable
        && (key.starts_with("color.")
            || [
                "core.quotepath",
                "log.abbrevcommit",
                "log.date",
                "log.decorate",
                "log.showroot",
            ]
            .contains(&key.as_str()))
}

/// Planning alone may stage and commit literal pathspecs. Keep this separate
/// from git(): ordinary commits still have unknown writes in other steps.
/// Whether `command` is a commit form that the `minimal` guard reads: a scoped
/// commit or a plain commit chain, with or without the hooks prefix.
pub fn is_commit_form(command: &str) -> bool {
    planning_commit(command).is_some() || plain_commit(command).is_some()
}

pub(crate) fn planning_commit(command: &str) -> Option<(Vec<String>, bool)> {
    let tokens = tokenise(command).ok()?;
    let words: Vec<_> = tokens
        .into_iter()
        .map(|token| match token {
            Token::Word(word) => Some(word),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if words.iter().any(|word| word.backslash) {
        return None;
    }
    let (program, args) = words.split_first()?;
    if program.literal().ok()? != "git" || program.assignment {
        return None;
    }
    let (args, hooks_off) = commit_hooks_prefix(args);
    let (sub, args) = args.split_first()?;
    // `-q` and `--quiet` only make git print less (contract 8, "Scoped commit forms").
    let quiet = |word: &Word| word.plain && matches!(word.text.as_str(), "-q" | "--quiet");
    let end = args.iter().position(|word| word.text == "--")?;
    let (options, paths) = (&args[..end], &args[end + 1..]);
    let options_ok = match sub.text.as_str() {
        "add" => options.len() <= 1 && options.iter().all(quiet),
        // One `-m` with the message, and at most one more `-m` that holds only trailer lines.
        "commit" => {
            let (mut messages, mut quiets, mut at) = (0, 0, 0);
            let mut ok = true;
            while ok && at < options.len() {
                let word = &options[at];
                if word.text == "-m" {
                    let value = options.get(at + 1).and_then(|value| value.literal().ok());
                    ok = match (messages, value) {
                        (0, Some(text)) => !text.is_empty(),
                        (1, Some(text)) => trailer_lines(text),
                        _ => false,
                    };
                    messages += 1;
                    at += 2;
                } else {
                    ok = quiet(word);
                    quiets += 1;
                    at += 1;
                }
            }
            ok && messages >= 1 && quiets <= 1
        }
        _ => false,
    };
    if !options_ok || paths.is_empty() {
        return None;
    }
    Some((literal_commit_paths(paths)?, hooks_off))
}

/// The most trailer lines that the second `-m` of a scoped commit may hold.
const MAX_TRAILER_LINES: usize = 8;

/// Whether `text` holds only commit trailer lines: 1 to [`MAX_TRAILER_LINES`] lines of
/// `Key: value`. A key is ASCII letters, digits and `-`, and starts with a letter or digit. A
/// value is not empty. No line is blank, so the text adds no paragraph to the message.
pub(crate) fn trailer_lines(text: &str) -> bool {
    let lines: Vec<&str> = text.split('\n').collect();
    !lines.is_empty()
        && lines.len() <= MAX_TRAILER_LINES
        && lines.iter().all(|line| {
            let Some((key, value)) = line.split_once(": ") else {
                return false;
            };
            key.bytes()
                .next()
                .is_some_and(|first| first.is_ascii_alphanumeric())
                && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !value.trim().is_empty()
                && !value.chars().any(char::is_control)
        })
}

/// Whether a command line stages or commits with git, in any form. A refusal
/// uses this only to name the accepted commit form; it allows nothing.
pub(crate) fn stages_or_commits(command: &str) -> bool {
    runs_git(command, &["add", "commit"])
}

/// Whether a command on the line runs `git push`.
pub(crate) fn pushes(command: &str) -> bool {
    runs_git(command, &["push"])
}

/// Whether the line is one plain push of the checked-out branch to the branch of the same
/// name on origin: `git push [-u | --set-upstream | -q | --quiet]... origin HEAD`. The form
/// cannot force, delete or name another ref (contract section 8, "`git push`").
pub(crate) fn plain_head_push(command: &str) -> bool {
    if command.contains(['$', '`', '<', '>', '\0', '\r', '\n']) {
        return false;
    }
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    let [cmd] = commands.as_slice() else {
        return false;
    };
    if !cmd.redirects.is_empty()
        || cmd
            .words
            .iter()
            .any(|word| word.assignment || word.literal().is_err())
    {
        return false;
    }
    let Some((first, rest)) = cmd.words.split_first() else {
        return false;
    };
    if program_name(first) != Ok("git") {
        return false;
    }
    let words: Vec<&str> = rest.iter().map(|word| word.text.as_str()).collect();
    let Some((&"push", rest)) = words.split_first() else {
        return false;
    };
    let (options, operands): (Vec<&str>, Vec<&str>) =
        rest.iter().partition(|word| word.starts_with('-'));
    options
        .iter()
        .all(|option| matches!(*option, "-u" | "--set-upstream" | "-q" | "--quiet"))
        && operands == ["origin", "HEAD"]
}

/// Whether a command on the line runs one of the Git subcommands `subcommands`.
fn runs_git(command: &str, subcommands: &[&str]) -> bool {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    commands.iter().any(|cmd| {
        let mut words = cmd.words.iter().skip_while(|word| word.assignment);
        if words.next().and_then(|word| program_name(word).ok()) != Some("git") {
            return false;
        }
        // Skip global options and the values of those that take one.
        while let Some(word) = words.next() {
            match word.text.as_str() {
                "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" => {
                    words.next();
                }
                option if option.starts_with('-') => {}
                sub => return subcommands.contains(&sub),
            }
        }
        false
    })
}

pub(crate) struct CommitPlan {
    pub added: Vec<String>,
    pub commit: Option<PlainCommit>,
    /// Every staging and commit command in the chain disables directory hooks.
    pub hooks_off: bool,
    pub has_hooks_prefix: bool,
}

pub(crate) struct PlainCommit {
    pub all: bool,
    pub paths: Vec<String>,
}

/// Minimal alone may commit the checked index. Accept only literal git calls,
/// with staging before a single commit, joined by `&&`.
pub(crate) fn plain_commit(command: &str) -> Option<CommitPlan> {
    if command.contains('\\') {
        return None;
    }
    let tokens = tokenise(command).ok()?;
    let mut segments = vec![Vec::new()];
    for token in tokens {
        match token {
            Token::Word(word) if !word.assignment && !word.ansi_escape => {
                word.literal().ok()?;
                segments.last_mut()?.push(word);
            }
            Token::Sep(Sep::And) => segments.push(Vec::new()),
            _ => return None,
        }
    }
    let mut plan = CommitPlan {
        added: Vec::new(),
        commit: None,
        hooks_off: true,
        has_hooks_prefix: false,
    };
    for words in segments {
        let [program, rest @ ..] = words.as_slice() else {
            return None;
        };
        if program.text != "git" || plan.commit.is_some() {
            return None;
        }
        let (rest, hooks_off) = commit_hooks_prefix(rest);
        plan.hooks_off &= hooks_off;
        plan.has_hooks_prefix |= hooks_off;
        let [verb, args @ ..] = rest else {
            return None;
        };
        match verb.text.as_str() {
            "add" => {
                let paths = if args.first().is_some_and(|word| word.text == "--") {
                    &args[1..]
                } else {
                    args
                };
                if paths.is_empty() {
                    return None;
                }
                plan.added.extend(literal_commit_paths(paths)?);
            }
            "commit" => {
                let mut commit = PlainCommit {
                    all: false,
                    paths: Vec::new(),
                };
                let mut at = 0;
                while let Some(word) = args.get(at) {
                    match word.text.as_str() {
                        "-m" | "-am" => {
                            commit.all |= word.text == "-am";
                            at += 1;
                            if args.get(at)?.literal().ok()?.is_empty() {
                                return None;
                            }
                        }
                        "-a" | "--all" => commit.all = true,
                        "-q" | "--quiet" => {}
                        "--" => {
                            commit.paths = literal_commit_paths(&args[at + 1..])?;
                            if commit.paths.is_empty() {
                                return None;
                            }
                            break;
                        }
                        _ => return None,
                    }
                    at += 1;
                }
                plan.commit = Some(commit);
            }
            _ => return None,
        }
    }
    Some(plan)
}

fn commit_hooks_prefix(words: &[Word]) -> (&[Word], bool) {
    match words {
        [flag, value, rest @ ..]
            if flag.literal() == Ok("-c") && value.literal() == Ok("core.hooksPath=/dev/null") =>
        {
            (rest, true)
        }
        _ => (words, false),
    }
}

fn literal_commit_paths(words: &[Word]) -> Option<Vec<String>> {
    words
        .iter()
        .map(|word| {
            let path = word.literal().ok()?;
            // Git expands quoted globs too. Colons introduce pathspec magic;
            // backslashes have different meanings on the supported platforms.
            (!path.is_empty()
                && !path.starts_with(['-', '/', '~'])
                && !path.contains(['*', '?', '[', ']', '{', '}', ':', '\\'])
                && !path.split('/').any(|part| part == "..")
                && !word.ansi_escape)
                .then(|| path.to_owned())
        })
        .collect()
}

/// The most working directories one command line may leave possible. A line
/// with more `cd` commands than this is not worth reading.
const MAX_DIRECTORIES: usize = 8;

/// Test-config repair admits read-only commands, but no redirects or background jobs.
pub(crate) fn repair_reads(command: &str) -> bool {
    if command.contains(['\0', '\r']) {
        return false;
    }
    let Ok(tokens) = tokenise(command) else {
        return false;
    };
    !tokens
        .iter()
        .any(|token| matches!(token, Token::Redirect(_) | Token::Sep(Sep::Background)))
        && read_only_programs(command)
        && git_reads_from_the_root(command)
}

/// The repair guard reads from the repository root only (contract, "test config repair"). A
/// planning step may name a folder inside the repository with `git -C`; here only `.` and `''`
/// may follow it.
fn git_reads_from_the_root(command: &str) -> bool {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    commands.iter().all(|cmd| {
        let words = &cmd.words;
        if words.first().is_none_or(|word| word.text != "git") {
            return true;
        }
        let mut i = 1;
        while let Some(word) = words.get(i).filter(|word| word.text.starts_with('-')) {
            match word.text.as_str() {
                "-C" => {
                    if !words
                        .get(i + 1)
                        .is_some_and(|dir| matches!(dir.text.as_str(), "" | "."))
                    {
                        return false;
                    }
                    i += 2;
                }
                "-c" => i += 2,
                _ => i += 1,
            }
        }
        true
    })
}

/// Read the words of one literal command, including its leading assignments.
pub(crate) fn simple_runner(command: &str) -> Option<Runner> {
    if command.contains(['\0', '\r']) || crate::broad::has_glob_markers(command) {
        return None;
    }
    let words = tokenise(command.strip_suffix('\n').unwrap_or(command))
        .ok()?
        .into_iter()
        .map(|token| match token {
            Token::Word(word) if word.literal().is_ok() && !word.assignment_tilde => Some(word),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let program_words = skip_assignments(&words);
    let program = program_words.first()?;
    let raw_name = match program_name(program) {
        Ok(name) => name,
        Err(_) => std::path::Path::new(&program.text)
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or(&program.text),
    };
    let name = normalized_program_name(raw_name);
    // The write parser keeps shell control words in its word list.
    if matches!(name, "cd" | "pushd" | "popd")
        || (program.plain
            && matches!(
                name,
                "!" | "time"
                    | "if"
                    | "then"
                    | "elif"
                    | "else"
                    | "fi"
                    | "case"
                    | "esac"
                    | "for"
                    | "select"
                    | "while"
                    | "until"
                    | "do"
                    | "done"
                    | "function"
                    | "coproc"
            ))
    {
        return None;
    }
    Some(Runner {
        program: name.into(),
        program_word: words.len() - program_words.len(),
        glob_words: words
            .iter()
            .map(|word| crate::broad::mask_literal_globs(&word.text))
            .collect(),
        cargo_may_edit: name == "cargo"
            && cargo_may_edit(
                &words[..words.len() - program_words.len()],
                &program_words[1..],
            ),
        words: words.iter().map(|word| word.text.clone()).collect(),
        ansi_escape: false,
        folders: vec![None],
    })
}

/// Return the listed inner runner after an exact one-word wrapper.
pub(crate) fn simple_runner_after(command: &str, prefix_words: usize) -> Option<Runner> {
    let mut runner = simple_runner(command)?;
    let assignments = runner.program_word;
    if prefix_words != assignments + 1 || prefix_words >= runner.words.len() {
        return None;
    }
    let program = std::path::Path::new(&runner.words[prefix_words])
        .file_name()?
        .to_str()?;
    runner.program = normalized_program_name(program).to_owned();
    runner.words.drain(assignments..prefix_words);
    runner.glob_words.drain(assignments..prefix_words);
    Some(runner)
}

pub(crate) fn simple_command_after(command: &str, prefix_words: usize) -> Option<String> {
    let runner = simple_runner_after(command, prefix_words)?;
    let mut words = Vec::with_capacity(runner.words.len());
    for (index, word) in runner.words.iter().enumerate() {
        if index < runner.program_word {
            let (name, value) = word.split_once('=')?;
            words.push(format!("{name}={}", shell_quote(value)));
        } else if index == runner.program_word {
            words.push(runner.program.clone());
        } else {
            words.push(shell_quote(word));
        }
    }
    Some(words.join(" "))
}

/// True when a shell line invokes Cargo directly or through a command wrapper.
pub(crate) fn has_cargo_command(command: &str) -> bool {
    if command.contains(['\0', '\r']) {
        return false;
    }
    let Ok(commands) =
        tokenise(command.strip_suffix('\n').unwrap_or(command)).and_then(split_commands)
    else {
        return false;
    };
    commands
        .iter()
        .any(|command| cargo_command_words(skip_assignments(&command.words)))
}

/// Whether any word of the line names Cargo, also as an argument of another
/// program, such as `slot.sh cargo test`. A line it cannot read counts as one.
pub(crate) fn names_cargo_anywhere(command: &str) -> bool {
    let Ok(commands) =
        tokenise(command.strip_suffix('\n').unwrap_or(command)).and_then(split_commands)
    else {
        return true;
    };
    commands
        .iter()
        .flat_map(|command| &command.words)
        .any(|word| {
            let text = word.literal().unwrap_or(&word.text);
            cargo_program_name(text.rsplit(['/', '\\']).next().unwrap_or(text))
        })
}

fn cargo_command_words(words: &[Word]) -> bool {
    let Some(program) = words.first() else {
        return false;
    };
    let name = program_name(program)
        .ok()
        .or_else(|| {
            std::path::Path::new(&program.text)
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
        })
        .unwrap_or(&program.text);
    let name = normalized_program_name(name);
    let args = &words[1..];
    if name == "cargo" {
        return true;
    }
    if name == "time" {
        let mut index = 0;
        while args
            .get(index)
            .is_some_and(|word| matches!(word.text.as_str(), "-p" | "--"))
        {
            index += 1;
        }
        return cargo_command_words(&args[index..]);
    }
    if name == "xcrun" {
        let mut index = 0;
        while args.get(index).is_some_and(|word| {
            matches!(
                word.text.as_str(),
                "-sdk" | "--sdk" | "-toolchain" | "--toolchain"
            )
        }) {
            if args.get(index + 1).is_none() {
                return false;
            }
            index += 2;
        }
        return cargo_command_words(&args[index..]);
    }
    if matches!(
        name,
        "env"
            | "command"
            | "exec"
            | "sudo"
            | "nice"
            | "timeout"
            | "nohup"
            | "xargs"
            | "script"
            | "stdbuf"
            | "arch"
            | "caffeinate"
            | "time"
            | "xcrun"
    ) {
        if name == "env" {
            let options = wrapper_options("env", args, false);
            if options
                .code
                .iter()
                .any(|word| word.literal().is_ok_and(has_cargo_command))
            {
                return true;
            }
        }
        return cargo_command_words(wrapped_program(name, args));
    }
    if matches!(name, "find" | "gfind" | "bfs") {
        for (index, word) in args.iter().enumerate() {
            if !matches!(word.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                continue;
            }
            let action = args[index + 1..]
                .iter()
                .take_while(|word| !matches!(word.text.as_str(), ";" | "+"));
            let action = action.cloned().collect::<Vec<_>>();
            if cargo_command_words(&action) {
                return true;
            }
        }
    }
    false
}

/// The working directories a command may run in: `None` is the root.
type Directories = Vec<Option<String>>;

fn union(into: &mut Directories, more: &[Option<String>]) {
    for dir in more {
        if !into.contains(dir) {
            into.push(dir.clone());
        }
    }
}

/// Read a line without running it. Unknown shell forms return a reason.
pub fn read(command: &str, workdir: Option<&str>) -> Result<Line, String> {
    read_for_step(command, workdir, None)
}

fn read_for_step(
    command: &str,
    workdir: Option<&str>,
    pull_request: Option<PullRequest>,
) -> Result<Line, String> {
    read_checked_for_step(command, workdir, None, pull_request).map_err(|error| match error {
        ReadError::Unknown(why)
        | ReadError::Link(why)
        | ReadError::Directory(why)
        | ReadError::LogicalDirectory(why) => why,
        ReadError::GitEnvironment => {
            "git environment assignments may redirect the checked repository".into()
        }
    })
}

#[cfg(test)]
pub(crate) fn read_checked(
    command: &str,
    workdir: Option<&str>,
    root: Option<&str>,
) -> Result<Line, ReadError> {
    read_checked_for_step(command, workdir, root, None)
}

pub(crate) fn read_checked_for_step(
    command: &str,
    workdir: Option<&str>,
    root: Option<&str>,
    pull_request: Option<PullRequest>,
) -> Result<Line, ReadError> {
    let result = read_checked_inner(command, workdir, root, pull_request, false, false);
    if matches!(result, Err(ReadError::Unknown(_))) && visible_git_c_writer(command) {
        return Err(unreadable_git_c_writer());
    }
    result
}

/// Read the known writes even if the line also runs an unknown program.
pub(crate) fn known_writes(command: &str, workdir: Option<&str>, root: &str) -> Option<Line> {
    let visible = visible_git_c_writer(command);
    if visible && read_checked_inner(command, workdir, Some(root), None, false, false).is_err() {
        // A writer in a separate repository outside the worktree. The scan can name its
        // writes only when it can inspect that repository and prove its worktree.
        if read_checked_inner(command, workdir, Some(root), None, false, true).is_ok()
            && let Ok(line) = read_checked_inner(command, workdir, Some(root), None, true, true)
        {
            return Some(line);
        }
        // The answer stays "unknown worktree". Keep the writes that the line names, so a
        // direct write beside the uncertain part is still seen as a direct write.
        let mut line =
            read_checked_inner(command, workdir, Some(root), None, true, false).unwrap_or_default();
        line.protected_worktree_unknown = true;
        return Some(line);
    }
    match read_checked_inner(command, workdir, Some(root), None, true, false) {
        Ok(line) => Some(line),
        Err(_) if visible => Some(unknown_protected_worktree()),
        Err(_) => None,
    }
}

/// Whether a write of the line goes to a path that depends on an expansion the scan does not
/// resolve, such as `$DEST` or `~user`. The scan reads the line with each such expansion
/// replaced by a marker, then looks for the marker in the places the line writes.
pub(crate) fn unresolved_write(command: &str, workdir: Option<&str>, root: &str) -> bool {
    let Some(marked) = mark_expansions(command) else {
        return false;
    };
    let Ok(line) = read_checked_inner(&marked, workdir, Some(root), None, true, false) else {
        return false;
    };
    let unresolved = |target: &Target| {
        target.raw.contains(UNRESOLVED)
            || target
                .cwd
                .as_deref()
                .is_some_and(|cwd| cwd.contains(UNRESOLVED))
    };
    line.commands.iter().any(|cmd| {
        cmd.targets
            .iter()
            .chain(&cmd.redirects)
            .chain(&cmd.subtrees)
            .chain(&cmd.bsd_subtrees)
            .chain(&cmd.removed)
            .chain(&cmd.restored)
            .chain(&cmd.restored_below)
            .chain(&cmd.hard_link_sources)
            .any(unresolved)
            || cmd.links.iter().any(|link| {
                link.places
                    .iter()
                    .any(|place| unresolved(&place.path) || unresolved(&place.target))
            })
    })
}

/// A line whose only unknown parts are plain calls to unlisted programs, with the
/// writes of its known commands. `None` when any other part cannot be read.
pub(crate) fn plain_unlisted_line(
    command: &str,
    workdir: Option<&str>,
    root: &str,
) -> Option<Line> {
    if visible_git_c_writer(command) {
        return None;
    }
    let line = read_checked_inner(command, workdir, Some(root), None, true, false).ok()?;
    (line.unlisted > 0
        && !line.unread
        && !line.protected_worktree_unknown
        && !line
            .commands
            .iter()
            .any(|command| command.protected_worktree_unknown))
    .then_some(line)
}

/// The line with its first word, a literal absolute or home path to a program such
/// as `~/bin/slot.sh`, spelled as the program's file name. Running a program reads
/// its file and does not write it, so the build-step rule for unlisted programs
/// reads this form. `None` when the first word is not such a path.
pub(crate) fn program_path_as_name(command: &str) -> Option<String> {
    let line = command.trim_start();
    let end = line.find(char::is_whitespace).unwrap_or(line.len());
    let (word, rest) = line.split_at(end);
    let path = word.strip_prefix("~/").or_else(|| word.strip_prefix('/'))?;
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b))
    {
        return None;
    }
    let name = path.rsplit('/').next()?;
    if name.is_empty() || name.bytes().all(|b| b == b'.') {
        return None;
    }
    Some(format!("{name}{rest}"))
}

fn unreadable_git_c_writer() -> ReadError {
    ReadError::Directory(
        "cannot fully read a line containing a git -C writer; run the git command separately"
            .into(),
    )
}

fn unknown_protected_worktree() -> Line {
    Line {
        protected_worktree_unknown: true,
        ..Line::default()
    }
}

fn read_checked_inner(
    command: &str,
    workdir: Option<&str>,
    root: Option<&str>,
    pull_request: Option<PullRequest>,
    keep_known: bool,
    // Accept a `git -C` folder outside the worktree when it is a separate repository
    // that `separate_repository` can prove. Only the personal-settings scan sets this.
    separate: bool,
) -> Result<Line, ReadError> {
    if crate::broad::has_glob_markers(command) {
        return Err(
            "unsupported control characters in shell words; write the command without them".into(),
        );
    }
    let commands = match tokenise(command).and_then(split_commands) {
        Ok(commands) => commands,
        Err(why) => {
            // This opaque view is used only to refuse the call, never to infer
            // its paths. It keeps literal commands around substitutions visible.
            if unreadable_code(command)
                .is_some_and(|commands| git_c_writer_with_parallel_cd(&commands))
            {
                return parallel_cd_refusal(keep_known);
            }
            return Err(if crate::broad::dynamic_printf_variable(command) {
                ReadError::Directory(format!(
                    "printf -v has a non-literal variable name and may set CDPATH ({why}); use a plain literal variable name"
                ))
            } else {
                ReadError::Unknown(why)
            });
        }
    };
    // A cd near a pipe or background job makes the folders of later commands
    // uncertain. Check before cd parsing can return Unknown and skip the guard.
    if git_c_writer_with_parallel_cd(&commands) {
        return parallel_cd_refusal(keep_known);
    }
    if git_environment_redirect(&commands) {
        return Err(ReadError::GitEnvironment);
    }
    if commands.iter().any(sets_backup_environment) {
        return Err("backup naming depends on an environment assignment; use explicit simple backup options in a separate command".into());
    }
    // `timeout <duration> <cmd>` writes what `<cmd>` writes (contract section 8, "Commands
    // under `timeout`"). Both readings drop the same words, so they stay in step.
    let commands: Vec<Command> = commands.into_iter().map(without_timeout).collect();
    let cdpath = commands.iter().any(sets_cd_search_path);
    let glob_commands: Vec<Command> = tokenise(&crate::broad::mask_quoted_globs(command))
        .and_then(split_commands)?
        .into_iter()
        .map(without_timeout)
        .collect();
    // An unknown program must not hide a malformed link elsewhere in the line.
    for cmd in &commands {
        let words = skip_assignments(&cmd.words);
        if !words.is_empty() && is_link_command(words).unwrap_or(false) {
            links(words, None).map_err(ReadError::Link)?;
        }
    }
    let start = workdir.filter(|dir| !dir.is_empty()).map(str::to_string);
    let mut now: Directories = vec![start];
    // Where a command may still run when the `cd` before an `&&` fails.
    let mut fallback: Directories = Vec::new();
    let mut line = Line::default();
    let mut mkdirs = Vec::new();
    let mut unknown = None;
    let mut git_folder_may_have_changed = false;
    let mut destination_may_have_changed = false;
    // Unknown commands may write. Known commands replace this with their facts.
    let mut possible_writes = vec![true; commands.len()];
    let mut git_c_writers = vec![false; commands.len()];
    let mut not_plain_git = false;

    for (index, (cmd, glob_cmd)) in commands.iter().zip(&glob_commands).enumerate() {
        if cmd.before != Some(Sep::And) {
            union(&mut now, &fallback);
            fallback.clear();
            mkdirs.clear();
        }
        let before = now.clone();

        let mut found = CommandWrites::default();
        let mut raws = Vec::new();
        let mut command_folders = before.clone();
        let mut sources = Vec::new();
        let mut bsd_operands = Vec::new();
        let mut flat_raws = None;
        let mut backup_transfer = None;
        let mut carried_transfer = None;
        let mut recursive_transfer = None;
        let mut file_transfer = None;
        let mut restored = Vec::new();
        let mut restore_pathspecs: Vec<String> = Vec::new();
        let mut restore_sources: Vec<String> = Vec::new();
        let mut restore_maybe_source: Option<String> = None;
        let mut removal = Removal::default();
        let mut git_writer = false;
        for (kind, file) in &cmd.redirects {
            let text = match file.literal() {
                Ok(text) => text,
                Err(_) if keep_known => {
                    line.unread = true;
                    continue;
                }
                Err(why) => return Err(why.into()),
            };
            let is_descriptor = text == "-" || text.bytes().all(|b| b.is_ascii_digit());
            let writes = match kind {
                Redirect::Write => true,
                Redirect::Duplicate => !is_descriptor,
                Redirect::Read => false,
            };
            if writes && !DISCARDS.contains(&text) {
                raws.push(text.to_string());
            }
        }

        let redirect_targets: Vec<_> = before
            .iter()
            .flat_map(|cwd| raws.iter().map(move |raw| target(raw, cwd)))
            .collect();
        found.redirects.extend(redirect_targets.iter().cloned());
        found.targets.extend(redirect_targets.iter().cloned());
        raws.clear();
        let original_words = skip_assignments(&cmd.words);
        // The separate-repository proof covers plain git commands only. Any other
        // command could change that repository or git's environment first.
        not_plain_git |= original_words.len() != cmd.words.len()
            || original_words
                .first()
                .is_none_or(|word| program_name(word) != Ok("git"));
        let git_words;
        let words = if original_words
            .first()
            .is_some_and(|word| program_name(word) == Ok("git"))
        {
            // The protected-file scan also checks writes outside the worktree.
            let (parsed, folders, ambiguous_folder) =
                match git_global_options(original_words, &before, root, !keep_known, separate) {
                    Ok(parsed) => parsed,
                    Err(ReadError::Unknown(why)) => {
                        unknown.get_or_insert(why);
                        if keep_known {
                            line.unread = true;
                            line.commands.push(found);
                        }
                        continue;
                    }
                    Err(error) => return Err(error),
                };
            let prefix_end = 1 + original_words.len() - parsed.len();
            let uses_c = original_words[1..prefix_end]
                .iter()
                .any(|word| word.text == "-C");
            git_writer = parsed
                .get(1)
                .is_some_and(|word| git_worktree_writer(&word.text));
            git_c_writers[index] = uses_c && git_writer;
            found.protected_worktree_unknown = keep_known && ambiguous_folder && git_writer;
            if uses_c
                && git_writer
                && (unknown.is_some()
                    || line.commands.iter().any(|command| {
                        !command.targets.is_empty()
                            || !command.links.is_empty()
                            || !command.carried.is_empty()
                            || command.restores_worktree
                            || command.runner.is_some()
                    }))
            {
                // Earlier writes can create a nested repository after the disk
                // check, changing git's config and worktree before it runs.
                git_folder_may_have_changed = true;
                found.protected_worktree_unknown |= keep_known;
            }
            git_words = parsed;
            command_folders = folders;
            git_words.as_slice()
        } else {
            original_words
        };
        let earlier_destination_command = destination_may_have_changed;
        destination_may_have_changed |= !matches!(
            words.first().and_then(|word| program_name(word).ok()),
            Some("cd" | "pushd")
        );
        if let Some(program) = words.first() {
            let name = match program_name(program) {
                Ok(name) => normalized_program_name(name),
                Err(why) => {
                    unknown.get_or_insert(why);
                    if keep_known {
                        // A program spelled as a path: judge it by its base name.
                        let base = program.text.rsplit('/').next().unwrap_or_default();
                        if !listed_program(base) && plain_call(base, program, &words[1..]) {
                            line.unlisted += 1;
                        } else {
                            line.unread = true;
                        }
                        line.commands.push(found);
                    }
                    continue;
                }
            };
            if name == "popd" {
                return Err("popd returns to a folder from an earlier command".into());
            }
            if name == "pushd"
                && words
                    .get(1)
                    .is_some_and(|word| word.literal().is_ok_and(|text| text.starts_with('+')))
            {
                return Err("pushd that rotates the folder stack".into());
            }
            // A literal pushd moves like cd; later relative paths join its folder.
            if name == "cd" || name == "pushd" {
                let next = change_directory(&now, &words[1..], cdpath, root, &mkdirs)?;
                let beside_pipe = [cmd.before, cmd.after]
                    .iter()
                    .any(|sep| matches!(sep, Some(Sep::Pipe | Sep::Background)));
                if beside_pipe {
                    return Err("cd next to a pipe or `&`".into());
                }
                if cmd.after == Some(Sep::And) {
                    union(&mut fallback, &now);
                    now = next;
                } else {
                    union(&mut now, &next);
                }
                if now.len() + fallback.len() > MAX_DIRECTORIES {
                    return Err("many `cd` commands".into());
                }
            } else if !is_link_command(words)? {
                if name == "gh"
                    && (cmd.words.len() != words.len()
                        || commands[..index].iter().any(sets_shell_variable))
                {
                    unknown.get_or_insert("gh after an environment assignment".into());
                    if keep_known {
                        line.unread = true;
                        line.commands.push(found);
                    }
                    continue;
                }
                let paths = match program_targets(words, pull_request) {
                    Ok(paths) => paths,
                    Err(why) => {
                        // Keep checking later directory changes even when an
                        // earlier program's writes are unknown.
                        unknown.get_or_insert(why);
                        if keep_known {
                            if !listed_program(name) && plain_call(name, &words[0], &words[1..]) {
                                line.unlisted += 1;
                            } else {
                                line.unread = true;
                            }
                            line.commands.push(found);
                        }
                        continue;
                    }
                };
                if is_runner(name) {
                    found.runner = Some(Runner {
                        program: name.into(),
                        words: cmd.words.iter().map(|word| word.text.clone()).collect(),
                        glob_words: glob_cmd
                            .words
                            .iter()
                            .map(|word| word.text.clone())
                            .collect(),
                        program_word: cmd.words.len() - words.len(),
                        ansi_escape: cmd.words.iter().any(|word| word.ansi_escape),
                        cargo_may_edit: name == "cargo"
                            && cargo_may_edit(
                                &cmd.words[..cmd.words.len() - words.len()],
                                &words[1..],
                            ),
                        folders: before.clone(),
                    });
                }
                removal = recursive_removal(words)?;
                found.plain_removal = cmd.redirects.is_empty() && plain_rm(words);
                if program_name(&words[0])? == "git"
                    && let Some(sub) = words.get(1)
                    && let Some(restore) = match sub.text.as_str() {
                        "restore" | "checkout" => Some(git_restore(&sub.text, &words[2..])?),
                        "switch" => Some(git_switch(&words[2..])?),
                        "stash" => git_stash(&words[2..])?,
                        _ => None,
                    }
                {
                    restore_pathspecs = restore.pathspecs;
                    restore_sources = restore.sources;
                    restore_maybe_source = restore.maybe_source;
                    restored = restore.places;
                    found.restores_worktree = restore.worktree;
                }
                if let Some(transfer) = transfer_operands(words, &paths)? {
                    sources.extend(transfer.sources.iter().cloned());
                    sources.extend(transfer.bsd_operands.iter().cloned());
                    bsd_operands.extend(transfer.bsd_operands.iter().cloned());
                    if transfer.recursive && !transfer.destination.is_empty() {
                        let mut flat = raws.clone();
                        flat.extend(paths);
                        flat_raws = Some(flat);
                        recursive_transfer = Some(transfer.clone());
                    } else if transfer.folder {
                        let mut flat = raws.clone();
                        flat.extend(paths);
                        flat_raws = Some(flat);
                        raws.extend(transfer.sources.iter().cloned());
                        raws.extend(transfer.destinations());
                    } else {
                        raws.extend(paths);
                        if matches!(name, "cp" | "install")
                            && !transfer.destination.is_empty()
                            && !transfer.no_directory
                            && !transfer.parents
                        {
                            file_transfer = Some(transfer.clone());
                        }
                    }
                    if transfer.recursive && transfer.destination.is_empty() {
                        recursive_transfer = Some(transfer.clone());
                    }
                    if transfer.backup_suffix.is_some() {
                        backup_transfer = Some(transfer.clone());
                    }
                    if transfer.keeps_links {
                        carried_transfer = Some(transfer);
                    }
                } else {
                    raws.extend(paths);
                }
            }
        }

        // Redirects were opened by the shell before git's -C or cd changes.
        if flat_raws.is_some() {
            found.flat_targets = Some(redirect_targets);
        }
        for cwd in &command_folders {
            found
                .bsd_subtrees
                .extend(bsd_operands.iter().map(|raw| target(raw, cwd)));
            found
                .restored
                .extend(restored.iter().map(|place| target(&place.raw, cwd)));
            found
                .restore_pathspecs
                .extend(restore_pathspecs.iter().map(|raw| RestorePathspec {
                    place: target(raw, cwd),
                    sources: restore_sources.clone(),
                    maybe_source: restore_maybe_source.clone(),
                }));
            for place in &restored {
                let real_root = root.is_some_and(|root| {
                    std::fs::metadata(root).is_ok_and(|metadata| metadata.is_dir())
                });
                if place.glob
                    || (real_root
                        && source_is_folder(root, cwd, &place.raw, true, false).unwrap_or(true))
                {
                    // Keep unreadable places: ordinary path resolution reports
                    // the error without calling a restore a link command.
                    found.restored_below.push(target(&place.raw, cwd));
                }
            }
            for operand in &removal.operands {
                // An unreadable removal operand stays a possible folder. The
                // path resolver below reports it without calling rm a link command.
                if source_is_folder(root, cwd, operand, false, !line.commands.is_empty())
                    .unwrap_or(true)
                {
                    found.removed.push(target(operand, cwd));
                }
            }
            found
                .removed
                .extend(removal.places.iter().map(|raw| target(raw, cwd)));
            if let Some(transfer) = &carried_transfer {
                found.carried.extend(transfer.carried(cwd));
            }
            if let Some(flat) = &flat_raws {
                found
                    .flat_targets
                    .get_or_insert_with(Vec::new)
                    .extend(flat.iter().map(|raw| target(raw, cwd)));
            }
            for raw in &raws {
                found.targets.push(Target {
                    raw: raw.clone(),
                    cwd: cwd.clone(),
                });
            }
            if let Some(transfer) = &file_transfer {
                for path in transfer.write_destinations(
                    root,
                    cwd,
                    &vec![false; transfer.sources.len()],
                    earlier_destination_command,
                )? {
                    if !found.targets.contains(&path) {
                        found.targets.push(path);
                    }
                }
            }
            if let Some(transfer) = &recursive_transfer {
                let folders = transfer.source_folders(root, cwd, !line.commands.is_empty())?;
                found.subtrees.extend(
                    transfer
                        .subtrees(&folders)
                        .iter()
                        .map(|raw| target(raw, cwd)),
                );
                if !transfer.destination.is_empty() {
                    found
                        .targets
                        .extend(transfer.sources.iter().map(|raw| target(raw, cwd)));
                    found.targets.extend(transfer.write_destinations(
                        root,
                        cwd,
                        &folders,
                        earlier_destination_command,
                    )?);
                }
            }
            if let Some(transfer) = &backup_transfer
                && let Some(suffix) = &transfer.backup_suffix
            {
                for destination in transfer.backup_destinations(root, cwd) {
                    // Renaming a destination to its backup can carry new links.
                    found.sources.push(target(&destination, cwd));
                    let backup = target(&format!("{destination}{suffix}"), cwd);
                    found.targets.push(backup.clone());
                    if let Some(flat) = &mut found.flat_targets {
                        flat.push(backup);
                    }
                }
            }
            if !words.is_empty() && is_link_command(words)? {
                let links = links(words, cwd.clone()).map_err(ReadError::Link)?;
                if program_name(&words[0])? == "cp" {
                    // Recursive hard-link copies can carry symlinks too. Their
                    // source operands are read from the working folder.
                    found.sources.extend(
                        links
                            .iter()
                            .map(|link| target(&link.places[0].target.raw, cwd)),
                    );
                    if let Some(transfer) =
                        transfer_operands(words, &program_targets(words, pull_request)?)?
                    {
                        let folders =
                            transfer.source_folders(root, cwd, !line.commands.is_empty())?;
                        found.subtrees.extend(
                            transfer
                                .subtrees(&folders)
                                .iter()
                                .map(|raw| target(raw, cwd)),
                        );
                        if links.iter().any(|link| !link.symbolic) && transfer.keeps_links {
                            found.carried.extend(transfer.carried(cwd));
                            if transfer.recursive {
                                found.hard_link_sources.extend(
                                    transfer
                                        .sources
                                        .iter()
                                        .zip(&folders)
                                        .filter(|(_, folder)| **folder)
                                        .map(|(source, _)| target(source, cwd)),
                                );
                            }
                        }
                    }
                } else {
                    for link in links.iter().filter(|link| !link.symbolic) {
                        found.carried.push(Carried {
                            source: link.places[0].target.clone(),
                            places: link.places.iter().map(|place| place.path.clone()).collect(),
                        });
                    }
                }
                found.links.extend(links);
            }
            found
                .sources
                .extend(sources.iter().map(|raw| target(raw, cwd)));
        }
        if removal.worktree {
            found.removed.push(target(".", &None));
        }
        if keep_known && (removal.worktree || found.restores_worktree) {
            for cwd in &command_folders {
                let place = target(".", cwd);
                if removal.worktree {
                    found.removed.push(place.clone());
                }
                if found.restores_worktree {
                    found.restored_below.push(place);
                }
                // Another repository can use config to select its worktree,
                // even on another volume. The no-run scan cannot inspect that
                // config safely, so it must protect any configured file.
                found.protected_worktree_unknown |= root.is_none_or(|root| {
                    !(separate && separate_repository(root, cwd.as_deref()))
                        && (crate::resolve::resolve(root, cwd.as_deref(), ".").is_err()
                            || check_git_folder(root, cwd.as_deref()).is_err())
                });
            }
        }
        if let Some(operands) = plain_mkdir_operands(cmd) {
            for cwd in &before {
                mkdirs.extend(operands.iter().map(|word| target(&word.text, cwd)));
            }
        }
        possible_writes[index] = git_writer
            || !found.targets.is_empty()
            || !found.links.is_empty()
            || !found.carried.is_empty()
            || found.runner.is_some()
            || found.restores_worktree;
        line.commands.push(found);
    }
    if separate && not_plain_git {
        return Err(ReadError::Directory(
            "a separate repository is proved only in a line of plain git commands".into(),
        ));
    }
    let concurrent_git_write =
        git_c_writes_concurrently(&commands, &git_c_writers, &possible_writes);
    if keep_known && concurrent_git_write {
        line.protected_worktree_unknown = true;
    }
    if !keep_known {
        if concurrent_git_write {
            return Err(ReadError::Directory(
                "a concurrent command may change the git -C folder or its repository; run git separately".into(),
            ));
        }
        if git_folder_may_have_changed {
            return Err(ReadError::Directory(
                "an earlier write may change the git -C folder or its repository; run git separately".into(),
            ));
        }
        if let Some(why) = unknown {
            return Err(ReadError::Unknown(why));
        }
    }
    let names = assigned_names(&commands);
    if let Some(why) = commands
        .iter()
        .find_map(|cmd| arithmetic_name_argument(cmd, &names))
    {
        return Err(ReadError::Unknown(why.into()));
    }
    if let Some(why) = commands.iter().find_map(environment_refusal) {
        return Err(ReadError::Unknown(why.into()));
    }
    Ok(line)
}

/// Whether a `printf` format holds `%n`, which stores a count in the variable that the
/// matching argument names. `%%` is a literal percent sign.
pub(crate) fn printf_format_stores_a_count(format: &str) -> bool {
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            continue;
        }
        // Flags, width and precision, then a length modifier. Bash reads all of them
        // before the letter.
        while chars.peek().is_some_and(|c| {
            c.is_ascii_digit()
                || matches!(
                    c,
                    '-' | '+'
                        | ' '
                        | '#'
                        | '.'
                        | '*'
                        | '\''
                        | 'l'
                        | 'h'
                        | 'j'
                        | 'z'
                        | 't'
                        | 'L'
                        | 'q'
                )
        }) {
            chars.next();
        }

        if chars.peek() == Some(&'n') {
            return true;
        }
    }
    false
}

/// Whether a command force-creates a branch or makes an orphan branch: `git checkout`
/// with `-B` or `--orphan`, or `git switch` with `-C`, `--force-create` or `--orphan`.
/// Git reads a long option by any unique prefix of its name. A command that this
/// reader cannot split is not judged here; the path rules read it.
pub fn moves_or_orphans_branch(command: &str) -> bool {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    commands.iter().any(|cmd| {
        let words = skip_assignments(&cmd.words);
        let Some((program, args)) = words.split_first() else {
            return false;
        };
        if program_name(program) != Ok("git") {
            return false;
        }
        let Some(at) = args
            .iter()
            .position(|word| matches!(word.text.as_str(), "checkout" | "switch"))
        else {
            return false;
        };
        let force = if args[at].text == "checkout" {
            'B'
        } else {
            'C'
        };
        args[at + 1..]
            .iter()
            .take_while(|word| word.text != "--")
            .any(|word| {
                let text = word.text.as_str();
                match text.strip_prefix("--") {
                    Some(long) => {
                        let key = long.split_once('=').map_or(long, |(key, _)| key);
                        (key.starts_with("or") && "orphan".starts_with(key))
                            || (key.starts_with("force-") && "force-create".starts_with(key))
                    }
                    None => text.starts_with('-') && text.contains(force),
                }
            })
    })
}

/// Whether a redirect target is one of the paths that bash opens as a network
/// connection.
pub(crate) fn network_device(target: &str) -> bool {
    target.starts_with("/dev/tcp/") || target.starts_with("/dev/udp/")
}

/// Whether an assignment to `name` can change which program a later word runs, or the
/// code that a listed program loads: the search path, the loader, the shell's start-up
/// file and word splitting, and the option files of `rg` and `perl`.
fn chooses_the_program(name: &str) -> bool {
    matches!(
        name,
        "PATH"
            | "ENV"
            | "BASH_ENV"
            | "IFS"
            | "GLOBIGNORE"
            | "SHELLOPTS"
            | "BASHOPTS"
            | "PS4"
            | "PROMPT_COMMAND"
            | "RIPGREP_CONFIG_PATH"
    ) || ["LD_", "DYLD_", "PERL5"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// A family of variables that change the code a program loads at start-up, as
/// "Start-up variables in steps that are not broad" in contract section 8 lists them.
pub struct StartUpFamily {
    /// The family as a denial names it.
    pub family: &'static str,
    /// The exact names.
    pub names: &'static [&'static str],
    /// The name prefixes.
    pub prefixes: &'static [&'static str],
    /// Name patterns, each a prefix and a suffix, such as `CARGO_TARGET_` and `_RUNNER`.
    pub patterns: &'static [(&'static str, &'static str)],
    /// When not empty, a value counts only if it holds one of these words, without
    /// regard to letter case. A value that the shell expands, or one that the line does
    /// not show, always counts.
    pub value_words: &'static [&'static str],
    /// Option prefixes, without regard to letter case. A value also counts when one of
    /// its words starts with one of these.
    pub value_options: &'static [&'static str],
    /// When not empty, a value counts unless every word of it is one of these, without
    /// regard to letter case.
    pub safe_values: &'static [&'static str],
}

/// The words of a Rust flags value that make the compiler or the documentation tool
/// start another program or load other code: a linker or link argument, a code
/// generation backend, a plugin, a test runner or builder, an extern crate, another
/// sysroot, or an argument file.
const RUST_FLAG_WORDS: &[&str] = &[
    "link",
    "extern",
    "sysroot",
    "codegen-backend",
    "plugin",
    "runtool",
    "test-builder",
    "@",
];

/// The Rust flag options that add a library search folder or a library: `-L` and `-l`,
/// also with the value in the same word.
const RUST_FLAG_OPTIONS: &[&str] = &["-l"];

/// Whether a word of `value` starts with one of `options`, without regard to letter
/// case. Words are split at white space, at the separator of encoded flags, and at the
/// quotes, brackets and commas of a TOML list.
fn value_has_option(value: &str, options: &[&str]) -> bool {
    value_words(value).any(|word| options.iter().any(|option| word.starts_with(option)))
}

/// The words of a value in lower case, split as `value_has_option` splits them.
fn value_words(value: &str) -> impl Iterator<Item = String> + '_ {
    value
        .split(|c: char| c.is_whitespace() || "\u{1f}\"',[]{}".contains(c))
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
}

/// The pytest options that load no code and name no file: output detail, the first
/// failure, capture, traceback style, colour and the order of failed tests.
const PYTEST_SAFE_OPTIONS: &[&str] = &[
    "-q",
    "-qq",
    "--quiet",
    "-v",
    "-vv",
    "-vvv",
    "--verbose",
    "-x",
    "--exitfirst",
    "-s",
    "-l",
    "--showlocals",
    "--capture=no",
    "--capture=sys",
    "--capture=fd",
    "--capture=tee-sys",
    "--tb=auto",
    "--tb=long",
    "--tb=short",
    "--tb=line",
    "--tb=native",
    "--tb=no",
    "-ra",
    "-rf",
    "-rfe",
    "-rs",
    "--no-header",
    "--no-summary",
    "--disable-warnings",
    "--strict-markers",
    "--color=yes",
    "--color=no",
    "--color=auto",
    "--lf",
    "--last-failed",
    "--ff",
    "--failed-first",
];

/// Whether a Rust flags value holds a linker or tool option.
fn rust_flags_count(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    RUST_FLAG_WORDS.iter().any(|word| lower.contains(word))
        || value_has_option(value, RUST_FLAG_OPTIONS)
}

/// The families of start-up variables.
pub const START_UP_VARIABLES: [StartUpFamily; 9] = [
    StartUpFamily {
        family: "a dynamic-loader variable",
        names: &["GCONV_PATH"],
        prefixes: &["LD_", "DYLD_"],
        patterns: &[],
        value_words: &[],
        value_options: &[],
        safe_values: &[],
    },
    StartUpFamily {
        family: "the program search path",
        names: &["PATH"],
        prefixes: &[],
        patterns: &[],
        value_words: &[],
        value_options: &[],
        safe_values: &[],
    },
    StartUpFamily {
        family: "a shell start-up variable",
        names: &[
            "BASH_ENV",
            "ENV",
            "ZDOTDIR",
            "SHELLOPTS",
            "BASHOPTS",
            "PROMPT_COMMAND",
            "PS4",
        ],
        prefixes: &["BASH_FUNC_"],
        patterns: &[],
        value_words: &[],
        value_options: &[],
        safe_values: &[],
    },
    StartUpFamily {
        family: "an interpreter or runner option variable",
        names: &[
            "NODE_OPTIONS",
            "NODE_PATH",
            "NPM_CONFIG_NODE_OPTIONS",
            "NPM_CONFIG_SCRIPT_SHELL",
            "PYTHONPATH",
            "PYTHONSTARTUP",
            "PYTHONHOME",
            "PYTHONUSERBASE",
            "PYTEST_PLUGINS",
            "PYTEST_DISABLE_PLUGIN_AUTOLOAD",
            "PERLLIB",
            "RUBYOPT",
            "RUBYLIB",
            "JAVA_TOOL_OPTIONS",
            "_JAVA_OPTIONS",
            "JDK_JAVA_OPTIONS",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
        ],
        prefixes: &["PERL5"],
        patterns: &[],
        value_words: &[],
        value_options: &[],
        safe_values: &[],
    },
    StartUpFamily {
        family: "a Rust compiler or Cargo tool variable",
        names: &[
            "RUSTC",
            "RUSTDOC",
            "CARGO_BUILD_RUSTC",
            "CARGO_BUILD_RUSTDOC",
            "CARGO_HOST_LINKER",
            "CARGO_HOME",
            "RUSTUP_TOOLCHAIN",
            "RUSTUP_HOME",
        ],
        prefixes: &[],
        patterns: &[("CARGO_TARGET_", "_RUNNER"), ("CARGO_TARGET_", "_LINKER")],
        value_words: &[],
        value_options: &[],
        safe_values: &[],
    },
    StartUpFamily {
        family: "a Rust flags variable with a linker or tool option",
        names: &[
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_ENCODED_RUSTDOCFLAGS",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_BUILD_RUSTDOCFLAGS",
            "CARGO_HOST_RUSTFLAGS",
        ],
        prefixes: &[],
        patterns: &[("CARGO_TARGET_", "_RUSTFLAGS")],
        value_words: RUST_FLAG_WORDS,
        value_options: RUST_FLAG_OPTIONS,
        safe_values: &[],
    },
    StartUpFamily {
        family: "the Go flags variable with a tool-exec option",
        names: &["GOFLAGS"],
        prefixes: &[],
        patterns: &[],
        value_words: &["exec", "overlay", "extld"],
        value_options: &[],
        safe_values: &[],
    },
    StartUpFamily {
        family: "the pytest options variable with an option that is not known to be safe",
        names: &["PYTEST_ADDOPTS"],
        prefixes: &[],
        patterns: &[],
        value_words: &[],
        value_options: &[],
        safe_values: PYTEST_SAFE_OPTIONS,
    },
    StartUpFamily {
        family: "a C or C++ compiler variable",
        names: &[
            "CC",
            "CXX",
            "HOST_CC",
            "HOST_CXX",
            "TARGET_CC",
            "TARGET_CXX",
        ],
        prefixes: &["CC_", "CXX_"],
        patterns: &[],
        value_words: &[],
        value_options: &[],
        safe_values: &[],
    },
];

/// The family of a Cargo `--config` option that can set a wrapper, runner or linker.
pub const CARGO_CONFIG_FAMILY: &str =
    "a Cargo configuration option that can set a wrapper, runner or linker";

/// The family of a start-up variable, without regard to letter case, or `None` when
/// `name` is not one. A `-` in the name counts as `_`, as npm reads it. `value` is the
/// value the line gives, or `None` when the line does not show it.
fn start_up_family(name: &str, value: Option<&str>) -> Option<&'static str> {
    let name = name
        .trim_end_matches('+')
        .to_ascii_uppercase()
        .replace('-', "_");
    let value = value.map(str::to_ascii_lowercase);
    START_UP_VARIABLES
        .iter()
        .find(|family| {
            let named = family.names.contains(&name.as_str())
                || family
                    .prefixes
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                || family.patterns.iter().any(|(prefix, suffix)| {
                    name.len() > prefix.len() + suffix.len()
                        && name.starts_with(prefix)
                        && name.ends_with(suffix)
                });
            named
                && ((family.value_words.is_empty()
                    && family.value_options.is_empty()
                    && family.safe_values.is_empty())
                    || value.as_deref().is_none_or(|value| {
                        family.value_words.iter().any(|word| value.contains(word))
                            || value_has_option(value, family.value_options)
                            || (!family.safe_values.is_empty()
                                && !value_words(value)
                                    .all(|word| family.safe_values.contains(&word.as_str())))
                    }))
        })
        .map(|family| family.family)
}

/// The builtins that set, export or read into a variable by its name.
fn sets_a_named_variable(program: &str) -> bool {
    matches!(
        program,
        "export"
            | "declare"
            | "typeset"
            | "local"
            | "readonly"
            | "read"
            | "printf"
            | "mapfile"
            | "readarray"
            | "getopts"
            | "let"
    )
}

/// Whether a line must be read as text by the start-up checks: it has a command
/// substitution or a process substitution.
fn start_up_reads_as_text(command: &str) -> bool {
    ["$(", "`", "<(", ">("]
        .iter()
        .any(|marker| command.contains(marker))
}

/// The first start-up variable that a shell line sets, with its family, or `None`
/// (contract section 8, "Start-up variables in steps that are not broad").
///
/// A variable counts when the line sets it in front of a command, in a command of its
/// own, through `env`, or through a builtin such as `export`. The check reads every
/// command of the line, whatever its program. A line that the reader cannot read, or
/// one with a command substitution, is read as text: any `NAME=` of the list counts,
/// whatever its value.
pub fn start_up_assignment(command: &str) -> Option<(String, &'static str)> {
    let as_text = || {
        let upper = command.to_ascii_uppercase();
        let bytes = upper.as_bytes();
        // Read once with names of letters, digits and `_`, and once with `-` too, so
        // that a name such as `npm_config_node-options` counts as well.
        for dash in [false, true] {
            let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || (dash && b == b'-');
            let mut at = 0;
            while at < bytes.len() {
                if ident(bytes[at]) && (at == 0 || !ident(bytes[at - 1])) {
                    let end = (at..bytes.len())
                        .find(|&i| !ident(bytes[i]))
                        .unwrap_or(bytes.len());
                    let name = &upper[at..end];
                    let rest = &upper[end..];
                    if (rest.starts_with('=') || rest.starts_with("+="))
                        && let Some(family) = start_up_family(name, None)
                    {
                        return Some((name.to_string(), family));
                    }
                    at = end;
                } else {
                    at += 1;
                }
            }
        }
        None
    };
    if start_up_reads_as_text(command) {
        return as_text();
    }
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return as_text();
    };
    for cmd in &commands {
        let names_env = cmd.words.iter().any(|word| {
            word.text
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|name| name == "env")
        });
        let builtin = skip_assignments(&cmd.words)
            .iter()
            .find(|word| !matches!(word.text.as_str(), "builtin" | "command"))
            .is_some_and(|word| sets_a_named_variable(&word.text));
        for word in &cmd.words {
            let (name, value) = match word.text.split_once('=') {
                Some((name, value)) => (name, (!word.dollar && !word.glob).then_some(value)),
                None => (word.text.as_str(), None),
            };
            let counts = if word.text.contains('=') {
                word.assignment || names_env || builtin
            } else {
                builtin
            };
            if counts && let Some(family) = start_up_family(name, value) {
                return Some((name.trim_end_matches('+').to_string(), family));
            }
        }
    }
    None
}

/// Whether the text of a Cargo `--config` option can set a wrapper, runner or linker:
/// a file, a key or value that names one, an `env` key, an `include` key that loads
/// another config file, an alias that passes its own `--config`, or a flags value with a
/// Rust flag word.
fn cargo_config_sets_a_tool(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    let Some((key, value)) = lower.split_once('=') else {
        return true;
    };
    if lower.ends_with(".toml") {
        return true;
    }
    let key: String = key
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\''))
        .collect();
    key.split('.').next() == Some("env")
        || key.split('.').any(|part| part == "include")
        || (key.split('.').next() == Some("alias") && value.contains("--config"))
        || ["wrapper", "runner", "link", "rustc", "rustdoc"]
            .iter()
            .any(|word| lower.contains(word))
        || (lower.contains("flags") && rust_flags_count(value))
}

/// The first Cargo `--config` option of a shell line that can set a wrapper, runner or
/// linker, as the denial names it, or `None` (contract section 8, "Start-up variables
/// in steps that are not broad").
///
/// The check reads the words after a `cargo` word, up to `--`. A line that the reader
/// cannot read, or one with a command substitution, is read as text: a `--config`
/// after `cargo` counts.
pub fn start_up_cargo_config(command: &str) -> Option<String> {
    let as_text = || {
        let lower = command.to_ascii_lowercase();
        let cargo = lower.find("cargo")?;
        lower[cargo..]
            .contains("--config")
            .then(|| "--config".to_string())
    };
    if start_up_reads_as_text(command) {
        return as_text();
    }
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return as_text();
    };
    for cmd in &commands {
        let Some(cargo) = cmd.words.iter().position(|word| {
            word.text
                .rsplit(['/', '\\'])
                .next()
                .map(str::to_ascii_lowercase)
                .is_some_and(|name| name == "cargo" || name == "cargo.exe")
        }) else {
            continue;
        };
        let mut words = cmd.words[cargo + 1..]
            .iter()
            .take_while(|word| word.text != "--");
        while let Some(word) = words.next() {
            let option = if word.text == "--config" {
                match words.next() {
                    Some(next) => next,
                    None => break,
                }
            } else if word.text.starts_with("--config=") {
                word
            } else {
                continue;
            };
            let text = option
                .text
                .strip_prefix("--config=")
                .unwrap_or(&option.text);
            if option.dollar || option.glob || cargo_config_sets_a_tool(text) {
                let key = text.split_once('=').map_or(text, |(key, _)| key).trim();
                return Some(format!("--config {key}"));
            }
        }
    }
    None
}

/// The first start-up variable or Cargo `--config` option that a shell line sets, with
/// its family, or `None` (contract section 8, "Start-up variables in steps that are not
/// broad").
pub fn start_up_setting(command: &str) -> Option<(String, &'static str)> {
    start_up_assignment(command)
        .or_else(|| start_up_cargo_config(command).map(|name| (name, CARGO_CONFIG_FAMILY)))
}

/// Why a command changes the shell or reaches outside it in a way that the path rules
/// do not read, or `None` when it does not (contract section 8).
fn environment_refusal(cmd: &Command) -> Option<&'static str> {
    const PROGRAM: &str = "an assignment to a variable that chooses the program that runs";
    const COUNT: &str = "a `printf` format with `%n`, which sets a variable";
    const NETWORK: &str = "a redirect from a network device";
    let assigned = |word: &Word| {
        word.text
            .split_once('=')
            .is_some_and(|(name, _)| chooses_the_program(name.trim_end_matches('+')))
    };
    // A runner runs code of the repository in any case, so such a variable adds
    // nothing there. The runner rules read a runner's variables.
    let runs_a_runner = skip_assignments(&cmd.words)
        .first()
        .is_some_and(|program| program_name(program).is_ok_and(is_runner));
    if !runs_a_runner && cmd.words.iter().take_while(|w| w.assignment).any(assigned) {
        return Some(PROGRAM);
    }
    if cmd
        .redirects
        .iter()
        .any(|(kind, word)| *kind == Redirect::Read && network_device(&word.text))
    {
        return Some(NETWORK);
    }
    let mut words = skip_assignments(&cmd.words);
    while words.first().is_some_and(|word| {
        word.literal()
            .is_ok_and(|text| matches!(text, "command" | "builtin" | "time" | "env"))
    }) {
        words = &words[1..];
        // `env NAME=value program` sets the variable for the program.
        let named = words.iter().take_while(|w| w.text.contains('=')).count();
        if words[..named].iter().any(assigned) {
            return Some(PROGRAM);
        }
        words = &words[named..];
    }
    let (program, args) = words.split_first()?;
    match program_name(program).ok()? {
        "printf" => {
            let format = args.iter().find(|word| word.text != "--")?;
            printf_format_stores_a_count(&format.text).then_some(COUNT)
        }
        _ => None,
    }
}

fn parallel_cd_refusal(keep_known: bool) -> Result<Line, ReadError> {
    if keep_known {
        Ok(Line {
            protected_worktree_unknown: true,
            ..Line::default()
        })
    } else {
        Err(ReadError::Directory(
            "git -C writes with cd and a pipe or background command; run the commands separately"
                .into(),
        ))
    }
}

/// Recognize a git -C writer for refusal only, without interpreting its
/// directory, configuration, targets or any other global option.
fn literal_git_c_writer(words: &[Word]) -> bool {
    if words
        .first()
        .is_none_or(|word| program_name(word) != Ok("git"))
    {
        return false;
    }
    let mut directory = false;
    let mut at = 1;
    while let Some(word) = words.get(at) {
        let Ok(text) = word.literal() else {
            // An opaque option or subcommand cannot prove that the literal
            // writer appearing later is harmless.
            at += 1;
            continue;
        };
        if text == "-C" {
            if words.get(at + 1).is_none() {
                return false;
            }
            directory = true;
            at += 2;
        } else if matches!(
            text,
            "-c" | "--config-env" | "--git-dir" | "--work-tree" | "--namespace"
        ) {
            at += 2;
        } else if text.starts_with('-') {
            at += 1;
        } else {
            return directory && git_worktree_writer(text);
        }
    }
    false
}

/// An opaque view is used only to refuse a call or protect the settings file.
fn visible_git_c_writer(command: &str) -> bool {
    // Past the nesting limit, refuse when the literal words still contain the
    // program, directory option and a writer verb. Do not guess their paths.
    fn deep_markers<'a>(parts: impl Iterator<Item = &'a str>) -> bool {
        let mut git = false;
        let mut directory = false;
        let mut writer = false;
        for part in parts {
            for word in part.split(|c: char| {
                c.is_whitespace() || matches!(c, '\'' | '"' | '`' | '(' | ')' | ';' | '&' | '|')
            }) {
                git |= word.rsplit('/').next() == Some("git");
                directory |= word == "-C";
                writer |= git_worktree_writer(word);
            }
        }
        git && directory && writer
    }
    // If the tail is malformed, keep a complete prefix before the last
    // unquoted operator. This view is only used for a conservative refusal.
    fn prefixes(command: &str) -> [Option<&str>; 2] {
        let mut quote = None;
        let mut escaped = false;
        let mut parentheses = 0usize;
        let mut end = None;
        let mut word_end = None;
        for (at, c) in command.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '\\' && quote != Some('\'') {
                escaped = true;
            } else if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && matches!(c, '\'' | '"' | '`') {
                quote = Some(c);
            } else if quote.is_none() && c == '(' {
                parentheses += 1;
            } else if quote.is_none() && c == ')' {
                parentheses = parentheses.saturating_sub(1);
            } else if quote.is_none() && parentheses == 0 {
                if matches!(c, ';' | '&' | '|' | '\n' | '<' | '>') {
                    end = Some(at);
                }
                if c.is_whitespace() {
                    word_end = Some(at);
                }
            }
        }
        [end, word_end].map(|at| at.filter(|at| *at > 0).map(|at| &command[..at]))
    }
    fn view(command: &str) -> Option<Vec<Command>> {
        tokenise(command)
            .and_then(split_commands)
            .ok()
            .or_else(|| unreadable_code(command))
    }
    // Substitutions are opaque in the ordinary shell view. Inspect their
    // literal command text only to refuse, never to determine write targets.
    fn substitutions(command: &str, depth: usize) -> bool {
        fn end(chars: &[char], start: usize) -> Option<usize> {
            let mut level = 1;
            let mut at = start;
            while at < chars.len() {
                match chars[at] {
                    '\\' => at += 2,
                    quote @ ('\'' | '"' | '`') => {
                        at += 1;
                        while at < chars.len() && chars[at] != quote {
                            if chars[at] == '\\' && quote != '\'' {
                                at += 1;
                            }
                            at += 1;
                        }
                        if at == chars.len() {
                            return None;
                        }
                        at += 1;
                    }
                    '(' => {
                        level += 1;
                        at += 1;
                    }
                    ')' => {
                        level -= 1;
                        at += 1;
                        if level == 0 {
                            return Some(at);
                        }
                    }
                    _ => at += 1,
                }
            }
            None
        }
        let chars: Vec<_> = command.chars().collect();
        let mut at = 0;
        let mut quote = None;
        while at < chars.len() {
            let c = chars[at];
            if c == '\\' && quote != Some('\'') {
                at += 2;
                continue;
            }
            if c == '\'' && quote != Some('"') {
                quote = if quote.is_some() { None } else { Some(c) };
                at += 1;
                continue;
            }
            if quote == Some('\'') {
                at += 1;
                continue;
            }
            if quote.is_none()
                && c == '#'
                // Bash starts a comment after a space, a tab or a newline only.
                && (at == 0 || " \t\n;|&()".contains(chars[at - 1]))
            {
                while at < chars.len() && chars[at] != '\n' {
                    at += 1;
                }
                continue;
            }
            if c == '"' {
                quote = if quote.is_some() { None } else { Some(c) };
                at += 1;
                continue;
            }
            if c == '$' && chars.get(at + 1) == Some(&'(') {
                let Some(finish) = end(&chars, at + 2) else {
                    break;
                };
                let code: String = chars[at + 2..finish - 1].iter().collect();
                if text(&code, depth + 1) {
                    return true;
                }
                at = finish;
                continue;
            }
            if c == '`' {
                let mut finish = at + 1;
                while finish < chars.len() && chars[finish] != '`' {
                    if chars[finish] == '\\' {
                        finish += 1;
                    }
                    finish += 1;
                }
                if finish >= chars.len() {
                    break;
                }
                let code: String = chars[at + 1..finish].iter().collect();
                if text(&code, depth + 1) {
                    return true;
                }
                at = finish + 1;
                continue;
            }
            at += 1;
        }
        false
    }
    fn text(command: &str, depth: usize) -> bool {
        if depth > 8 {
            return deep_markers(std::iter::once(command));
        }
        view(command)
            .or_else(|| prefixes(command).into_iter().flatten().find_map(view))
            .is_some_and(|commands| {
                commands
                    .iter()
                    .any(|command| program(&command.words, depth))
            })
            || substitutions(command, depth)
    }
    fn program(mut words: &[Word], depth: usize) -> bool {
        if depth > 8 {
            return deep_markers(words.iter().map(|word| word.text.as_str()));
        }
        loop {
            words = skip_assignments(words);
            let prefix = signing_prefix_len(words);
            if prefix == 0 {
                break;
            }
            words = &words[prefix..];
        }
        if literal_git_c_writer(words) {
            return true;
        }
        let Some(name) = words.first().and_then(|word| program_name(word).ok()) else {
            return false;
        };
        let args = &words[1..];
        if name == "eval" {
            let args = if args.first().is_some_and(|word| word.text == "--") {
                &args[1..]
            } else {
                args
            };
            let code = args
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            return text(&code, depth + 1);
        }
        if matches!(name, "find" | "gfind" | "bfs") {
            let mut at = 0;
            while at < args.len() {
                if matches!(
                    args[at].text.as_str(),
                    "-exec" | "-execdir" | "-ok" | "-okdir"
                ) {
                    let start = at + 1;
                    let end = args[start..]
                        .iter()
                        .position(|word| matches!(word.text.as_str(), ";" | "+"))
                        .map_or(args.len(), |offset| start + offset);
                    if program(&args[start..end], depth + 1) {
                        return true;
                    }
                    at = end.saturating_add(1);
                } else {
                    at += 1;
                }
            }
            return false;
        }
        if code_runner(name) == Some(CodeRunner::Shell) {
            return inline_code(name, CodeRunner::Shell, args)
                .0
                .iter()
                .any(|word| word.literal().is_ok() && text(&word.text, depth + 1));
        }
        if name == "busybox" {
            return program(args, depth + 1);
        }
        if name == "script"
            && script_codes(args)
                .iter()
                .any(|word| word.literal().is_ok() && text(&word.text, depth + 1))
        {
            return true;
        }
        if name == "command"
            && args
                .iter()
                .take_while(|word| word.text.starts_with('-'))
                .any(|word| matches!(word.text.as_str(), "-v" | "-V"))
        {
            return false;
        }
        if matches!(
            name,
            "env"
                | "command"
                | "exec"
                | "sudo"
                | "nice"
                | "timeout"
                | "nohup"
                | "xargs"
                | "script"
                | "stdbuf"
                | "arch"
                | "caffeinate"
        ) {
            if name == "env" {
                let options = wrapper_options("env", args, false);
                let rest = args
                    .get(options.used..)
                    .unwrap_or_default()
                    .iter()
                    .map(|word| shell_quote(&word.text))
                    .collect::<Vec<_>>()
                    .join(" ");
                if options.code.iter().any(|word| {
                    word.literal().is_ok() && text(&format!("{} {rest}", word.text), depth + 1)
                }) {
                    return true;
                }
            }
            return program(wrapped_program(name, args), depth + 1);
        }
        false
    }
    text(command, 0)
}

/// Keep unreadable cd forms from hiding a literal git -C writer when cd is
/// beside a pipe or may overlap a background job. No disk resolution is needed.
fn git_c_writer_with_parallel_cd(commands: &[Command]) -> bool {
    let mut background = false;
    let parallel_cd = commands.iter().any(|cmd| {
        let beside = [cmd.before, cmd.after]
            .iter()
            .any(|sep| matches!(sep, Some(Sep::Pipe | Sep::Background)));
        let cd = skip_assignments(&cmd.words)
            .first()
            .is_some_and(|word| matches!(program_name(word), Ok("cd" | "pushd" | "popd")));
        let overlaps = cd && (beside || background);
        background |= cmd.after == Some(Sep::Background);
        overlaps
    });
    parallel_cd
        && commands
            .iter()
            .any(|cmd| literal_git_c_writer(skip_assignments(&cmd.words)))
}

/// Pipelines run together. `&` backgrounds the entire preceding &&/|| list,
/// which can then overlap later commands. Unknown programs may write.
fn git_c_writes_concurrently(
    commands: &[Command],
    git_c_writers: &[bool],
    possible_writes: &[bool],
) -> bool {
    let mut background_git = false;
    let mut background_writer = false;
    let mut job_git = false;
    let mut job_writer = false;
    let mut at = 0;
    while at < commands.len() {
        let mut git = false;
        let mut writers = 0;
        loop {
            git |= git_c_writers[at];
            writers += usize::from(possible_writes[at]);
            if commands[at].after != Some(Sep::Pipe) || at + 1 == commands.len() {
                break;
            }
            at += 1;
        }
        if git && writers > 1 {
            return true;
        }
        job_git |= git;
        job_writer |= writers > 0;
        let end = commands[at].after;
        if !matches!(end, Some(Sep::And | Sep::Or)) || at + 1 == commands.len() {
            if job_git && background_writer || job_writer && background_git {
                return true;
            }
            if end == Some(Sep::Background) {
                background_git |= job_git;
                background_writer |= job_writer;
            }
            job_git = false;
            job_writer = false;
        }
        at += 1;
    }
    false
}

/// Fold only the cd text. Recognise absolute root spellings through symlinks
/// before the operand is joined and read on disk.
pub(crate) fn logical_cwd(root: &str, cwd: Option<&str>) -> Result<Option<String>, ReadError> {
    let Some(cwd) = cwd else { return Ok(None) };
    if let Ok(folder) = crate::normalise::normalise(root, None, cwd) {
        return Ok(Some(folder));
    }
    let cd_path = std::path::Path::new(root).join(cwd);
    let mut folded = std::path::PathBuf::new();
    for part in cd_path.components() {
        match part {
            std::path::Component::ParentDir => {
                folded.pop();
            }
            std::path::Component::CurDir => {}
            _ => folded.push(part),
        }
    }
    let canonical_root = std::fs::canonicalize(root).ok();
    if folded.is_absolute()
        && let Some(canonical_root) = canonical_root.as_ref().and_then(|path| path.to_str())
    {
        let mut prefix = folded.as_path();
        let mut suffix = Vec::new();
        loop {
            match std::fs::canonicalize(prefix) {
                Ok(mut folder) => {
                    for part in suffix.iter().rev() {
                        folder.push(part);
                    }
                    if let Some(folder) = folder.to_str()
                        && let Ok(folder) =
                            crate::normalise::normalise(canonical_root, None, folder)
                    {
                        return Ok(Some(folder));
                    }
                    break;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    let (Some(name), Some(parent)) = (prefix.file_name(), prefix.parent()) else {
                        break;
                    };
                    suffix.push(name);
                    prefix = parent;
                }
                Err(_) => break,
            }
        }
    }
    // An unrelated outside cwd needs no logical candidate. Its relative writes
    // still get the ordinary outside-root checks. Do not mistake it for a root alias.
    let root_alias = canonical_root.as_ref().is_some_and(|canonical_root| {
        let Some(canonical_text) = canonical_root.to_str() else {
            return false;
        };
        let root_is_alias = crate::normalise::normalise(canonical_text, None, root).is_err();
        cd_path.ancestors().any(|prefix| {
            std::fs::canonicalize(prefix).is_ok_and(|folder| folder == *canonical_root)
                && (root_is_alias
                    || prefix.to_str().is_some_and(|prefix| {
                        crate::normalise::normalise(canonical_text, None, prefix).is_err()
                    }))
        })
    });
    if root_alias {
        return Err(ReadError::LogicalDirectory(format!(
            "cannot place the logical cd folder `{cwd}` inside `{root}`"
        )));
    }
    Ok(None)
}

fn destination_is_folder(
    root: Option<&str>,
    cwd: &Option<String>,
    destination: &str,
    earlier_command: bool,
) -> Result<Vec<Target>, ReadError> {
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    match std::fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(Vec::new()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(_) => return Ok(vec![target(destination, cwd)]),
    }
    let physical = std::path::Path::new(root)
        .join(cwd.as_deref().unwrap_or(""))
        .join(destination);
    // Resolve the cd folder before adding children, so path resolution does not
    // also put a child below a different spelling that is a file.
    let physical_cwd = cwd
        .as_deref()
        .and_then(|cwd| {
            let folder = std::fs::canonicalize(std::path::Path::new(root).join(cwd)).ok()?;
            let canonical_root = std::fs::canonicalize(root).ok()?;
            Some(
                folder
                    .strip_prefix(&canonical_root)
                    .unwrap_or(&folder)
                    .to_str()?
                    .to_string(),
            )
        })
        .or_else(|| cwd.clone());
    let mut candidates = vec![(physical, target(destination, &physical_cwd))];
    // cd folds its folder logically; the operand still goes to the kernel as written.
    let logical = if std::path::Path::new(destination).is_absolute() {
        None
    } else {
        logical_cwd(root, cwd.as_deref())?
    }
    .map(|path| {
        let spelling = std::path::Path::new(&path).join(destination);
        (
            std::path::Path::new(root).join(&spelling),
            target(
                spelling.to_str().expect("UTF-8 path parts stay UTF-8"),
                &None,
            ),
        )
    });
    candidates.extend(logical);
    let mut folders = Vec::new();
    for (path, spelling) in candidates {
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_dir() => folders.push(spelling),
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                // An earlier command may create this destination as a folder.
                if earlier_command {
                    folders.push(spelling);
                }
            }
            // Keep the possible child target and let path resolution explain the
            // unreadable path, rather than calling the copy a link command.
            Err(_) => folders.push(spelling),
        }
    }
    Ok(folders)
}

fn source_is_folder(
    root: Option<&str>,
    cwd: &Option<String>,
    source: &str,
    follows_source_links: bool,
    earlier_command: bool,
) -> Result<bool, ReadError> {
    if source.ends_with('/') || source.ends_with("/.") {
        return Ok(true);
    }
    let Some(root) = root else { return Ok(true) };
    match std::fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        // Without a real root, no source can be proven to be a file. Preserve
        // the conservative text-only checks used by synthetic callers.
        Ok(_) => return Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(true);
        }
        Err(error) => {
            return Err(ReadError::Link(format!(
                "cannot inspect repository root `{root}`: {error}; use a readable repository root"
            )));
        }
    }
    let path = std::path::Path::new(root)
        .join(cwd.as_deref().unwrap_or(""))
        .join(source);
    let logical = if std::path::Path::new(source).is_absolute() {
        None
    } else {
        logical_cwd(root, cwd.as_deref())?
    }
    .map(|path| std::path::Path::new(root).join(path).join(source));
    let mut folder = false;
    for path in std::iter::once(path).chain(logical) {
        let metadata = if follows_source_links {
            std::fs::metadata(&path)
        } else {
            std::fs::symlink_metadata(&path)
        };
        match metadata {
            Ok(metadata) => folder |= metadata.is_dir(),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                // An earlier command may create this source as a folder before
                // the transfer runs. A single-command missing source stays a file.
                folder |= earlier_command;
            }
            Err(error) => {
                return Err(ReadError::Link(format!(
                    "cannot inspect source `{source}`: {error}; use a readable source"
                )));
            }
        }
    }
    Ok(folder)
}

/// One argument of `test` or `[`, as the path rules see it.
pub(crate) struct TestWord<'a> {
    pub(crate) text: &'a str,
    /// The shell does not expand the word.
    pub(crate) literal: bool,
    /// The word is expanded outside quotes, so it can become several words.
    pub(crate) splits: bool,
}

/// Whether a `test` or `[` call with an expanded word may run `-v NAME`, which
/// evaluates the subscript in `NAME`. With every word literal, the caller's own `-v`
/// rule decides. An expanded word can become `-v` or its operand, whatever its text
/// holds: a quote form or a file name can supply a `[`. So such a call passes only in
/// the forms where the count and the literal operator leave no place for `-v`:
///
/// - one argument that cannot split, which bash tests as a string;
/// - two arguments, the first a literal `!` or a literal unary operator other than
///   `-v`, `-R`, `-a` and `-o`;
/// - three arguments, the second a literal binary operator.
///
/// In the last two forms no operand may split: more words would change the count.
pub(crate) fn test_expansion_may_read_a_name(program: &str, words: &[TestWord]) -> bool {
    const BINARY: &[&str] = &[
        "=", "==", "!=", "<", ">", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef",
    ];
    let words = match (program, words.split_last()) {
        ("[", Some((close, rest))) if close.literal && close.text == "]" => rest,
        _ => words,
    };
    if words.iter().all(|word| word.literal) {
        return false;
    }
    let unary = |word: &TestWord| {
        word.literal
            && (word.text == "!"
                || (word.text.len() == 2
                    && word.text.starts_with('-')
                    && word.text.as_bytes()[1].is_ascii_alphabetic()
                    && !matches!(word.text, "-v" | "-R" | "-a" | "-o")))
    };
    let one_word = |word: &TestWord| !word.splits;
    match words {
        [only] => only.splits,
        [first, operand] => !(unary(first) && one_word(operand)),
        [left, operator, right] => {
            !(operator.literal
                && BINARY.contains(&operator.text)
                && one_word(left)
                && one_word(right))
        }
        _ => true,
    }
}

/// Why a `printf` or `test` call can make bash read a variable's value as arithmetic, or
/// `None` when it cannot. `printf -v NAME` and `test -v NAME` evaluate the array subscript
/// in `NAME`, and a subscript such as `$(cmd)` runs `cmd` (contract section 8, "Arithmetic
/// in expansions"). `names` holds the variables that the line assigns.
fn arithmetic_name_argument(cmd: &Command, names: &Names) -> Option<&'static str> {
    const PRINTF: &str = "a `printf -v` variable name that is not a plain name";
    const PRINTF_OPTION: &str = "a `printf` option word with an expansion, which can be `-v`";
    const TEST: &str = "a `test -v` operand that is not a plain name";
    const TEST_VARIABLE: &str =
        "a `test` argument with a variable that the line sets, which can expand to `-v`";
    const TEST_EXPANSION: &str =
        "a `test` argument that the shell expands, which can read as `-v` or its operand";
    let plain_name =
        |word: Option<&Word>| word.is_some_and(|w| w.literal().is_ok_and(assignment_name));
    let mut words = skip_assignments(&cmd.words);
    // `command`, `builtin` and `time` still run the shell's own `printf` and `test`.
    while words.first().is_some_and(|word| {
        word.literal()
            .is_ok_and(|text| matches!(text, "command" | "builtin" | "time"))
    }) {
        words = &words[1..];
    }
    let (program, args) = words.split_first()?;
    match program_name(program).ok()? {
        "printf" => {
            let mut at = 0;
            while let Some(word) = args.get(at) {
                let Ok(text) = word.literal() else {
                    return Some(if word.text.starts_with("-v") {
                        PRINTF
                    } else {
                        PRINTF_OPTION
                    });
                };
                if text == "--" || !text.starts_with('-') {
                    break;
                }
                if text == "-v" {
                    if !plain_name(args.get(at + 1)) {
                        return Some(PRINTF);
                    }
                    at += 1;
                } else if let Some(name) = text.strip_prefix("-v")
                    && !assignment_name(name)
                {
                    return Some(PRINTF);
                }
                at += 1;
            }
            None
        }
        "test" | "[" => {
            for (at, word) in args.iter().enumerate() {
                if word.literal() == Ok("-v") && !plain_name(args.get(at + 1)) {
                    return Some(TEST);
                }
                if names.used_by(word) {
                    return Some(TEST_VARIABLE);
                }
            }
            // An expanded word can become `-v` or its operand. The text of such a word
            // says nothing: a quote form or a file name can supply the `[`.
            let words: Vec<TestWord> = args
                .iter()
                .map(|word| {
                    let literal = word.literal().is_ok() && !word.ansi_escape;
                    TestWord {
                        text: &word.text,
                        literal,
                        splits: !literal && (word.plain || word.glob || word.tilde),
                    }
                })
                .collect();
            test_expansion_may_read_a_name(program_name(program).ok()?, &words)
                .then_some(TEST_EXPANSION)
        }
        _ => None,
    }
}

fn sets_cd_search_path(command: &Command) -> bool {
    let assignment = command.words.iter().any(|word| {
        word.assignment
            && word
                .text
                .split_once('=')
                .is_some_and(|(name, _)| matches!(name, "CDPATH" | "CDPATH+"))
    });
    let words = skip_assignments(&command.words);
    let printf = words
        .first()
        .is_some_and(|word| program_name(word) == Ok("printf"));
    assignment
        || printf
            && words.iter().enumerate().any(|(at, word)| {
                let variable = if word.text == "-v" {
                    words.get(at + 1).map(|word| (word, word.text.as_str()))
                } else {
                    word.text.strip_prefix("-v").map(|name| (word, name))
                };
                variable.is_some_and(|(word, name)| {
                    word.literal().is_err()
                        || name.contains('$')
                        || name == "CDPATH"
                        || name.starts_with("CDPATH[")
                })
            })
}

fn is_link_command(words: &[Word]) -> Result<bool, String> {
    match program_name(&words[0])? {
        "ln" | "link" | "mklink" => Ok(true),
        "cp" => {
            let mut args = words[1..].iter();
            while let Some(word) = args.next() {
                let text = word.text.as_str();
                if text == "--" {
                    break;
                }
                let option = text.split('=').next().unwrap_or(text);
                if (option.starts_with("--s") && "--symbolic-link".starts_with(option))
                    || (option.starts_with("--l") && "--link".starts_with(option))
                {
                    return Ok(true);
                }
                if text.starts_with("--") {
                    if !text.contains('=')
                        && matches!(
                            long_transfer_option("cp", option),
                            Some(TransferOption::Directory | TransferOption::Value)
                        )
                    {
                        args.next();
                    }
                } else if let Some(cluster) = text.strip_prefix('-') {
                    for (at, flag) in cluster.char_indices() {
                        if matches!(flag, 's' | 'l') {
                            return Ok(true);
                        }
                        if matches!(
                            short_transfer_option("cp", flag),
                            Some(TransferOption::Directory | TransferOption::Value)
                        ) {
                            if cluster[at + flag.len_utf8()..].is_empty() {
                                args.next();
                            }
                            break;
                        }
                    }
                }
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn target(raw: &str, cwd: &Option<String>) -> Target {
    Target {
        raw: raw.into(),
        cwd: cwd.clone(),
    }
}

fn join_folder(cwd: &Option<String>, folder: &str) -> Option<String> {
    if folder.is_empty() {
        cwd.clone()
    } else if folder.starts_with('/') || has_drive(folder) {
        Some(folder.into())
    } else {
        Some(match cwd {
            Some(cwd) => format!("{cwd}/{folder}"),
            None => folder.into(),
        })
    }
}

fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((folder, _)) => folder,
        None => "",
    }
}

fn basename(source: &str) -> Result<&str, String> {
    match source.trim_end_matches('/').rsplit('/').next() {
        Some(name) if !matches!(name, "" | "." | "..") => Ok(name),
        _ => Err(
            "a link source with no file name; name the source and destination explicitly".into(),
        ),
    }
}

fn link_transfer_name(source: &str, recursive_copy: bool) -> Result<&str, String> {
    if recursive_copy
        && let Some(name @ ("." | "..")) = source.trim_end_matches('/').rsplit('/').next()
    {
        return Ok(name);
    }
    basename(source)
}

pub(crate) fn make_link(
    source: &str,
    places: Vec<String>,
    cwd: &Option<String>,
    symbolic: bool,
    relative: bool,
) -> Link {
    let places: Vec<_> = places
        .into_iter()
        .map(|path| {
            let source_cwd = if symbolic && !relative {
                join_folder(cwd, parent(&path))
            } else {
                cwd.clone()
            };
            LinkPlace {
                path: target(&path, cwd),
                target: target(source, &source_cwd),
            }
        })
        .collect();
    Link {
        symbolic,
        targets: vec![places[0].target.clone(), places[0].path.clone()],
        places,
    }
}

/// Read link forms rather than treating relative symlink text as a source file.
fn links(words: &[Word], cwd: Option<String>) -> Result<Vec<Link>, String> {
    let program = program_name(&words[0])?;
    let mut args = words[1..].iter();
    let mut sources = Vec::new();
    let mut symbolic = program == "mklink";
    let mut relative = false;
    let mut directory = None;
    let mut no_directory = false;
    let mut options_end = false;
    let mut recursive_copy = false;
    while let Some(word) = args.next() {
        let text = word.literal()?;
        if program == "mklink" && text.starts_with('/') {
            match text.to_ascii_uppercase().as_str() {
                "/D" => {}
                "/H" => symbolic = false,
                "/J" => relative = true,
                _ => return Err("an unknown mklink flag; use /D, /H or /J".into()),
            }
        } else if !options_end && text == "--" {
            options_end = true;
        } else if !options_end && text.starts_with('-') && text != "-" {
            if program == "link" || program == "mklink" {
                return Err(
                    "a link option the core cannot read; name the two paths without options".into(),
                );
            }
            match text {
                "--symbolic" if program == "ln" => symbolic = true,
                "--symbolic-link" if program == "cp" => symbolic = true,
                "--link" if program == "cp" => symbolic = false,
                "--relative" if program == "ln" => relative = true,
                "--no-target-directory" => no_directory = true,
                "--force" | "--no-dereference" | "--verbose" | "--interactive" | "--logical" | "--physical" => {},
                "--recursive" if program == "cp" => recursive_copy = true,
                "--target-directory" => {
                    directory = Some(args.next().ok_or("a link target directory is missing; give -t a folder")?.literal()?.to_string());
                }
                _ if text.starts_with("--target-directory=") => {
                    directory = text.strip_prefix("--target-directory=").map(str::to_string);
                }
                _ if !text.starts_with("--") => {
                    let cluster = &text[1..];
                    for (at, flag) in cluster.char_indices() {
                        match flag {
                            's' => symbolic = true,
                            'l' if program == "cp" => symbolic = false,
                            'r' if program == "ln" => relative = true,
                            'r' | 'R' if program == "cp" => recursive_copy = true,
                            'T' => no_directory = true,
                            'f' | 'n' | 'v' | 'i' | 'L' | 'P' => {},
                            't' => {
                                let rest = &cluster[at + flag.len_utf8()..];
                                directory = Some(if rest.is_empty() {
                                    args.next().ok_or("a link target directory is missing; give -t a folder")?.literal()?.to_string()
                                } else { rest.to_string() });
                                break;
                            }
                            _ => return Err("a link option with unknown writes; run a plain link command without backup options".into()),
                        }
                    }
                }
                _ => return Err("a link option with unknown writes; run a plain link command without backup options".into()),
            }
        } else {
            sources.push(if program == "mklink" {
                text.replace('\\', "/")
            } else {
                text.to_string()
            });
        }
    }
    if matches!(program, "link" | "mklink") {
        if sources.len() != 2 {
            return Err("a link command needs two paths; name the source and destination".into());
        }
        if program == "mklink" {
            sources.swap(0, 1);
        }
        return Ok(vec![make_link(
            &sources[0],
            vec![sources[1].clone()],
            &cwd,
            symbolic,
            relative,
        )]);
    }
    if sources.is_empty()
        || directory.as_deref() == Some("")
        || (directory.is_some() && no_directory)
    {
        return Err("a link destination is not clear; name the source and destination".into());
    }
    let mut result = Vec::new();
    if let Some(dir) = directory {
        for source in sources {
            let path = format!(
                "{}/{name}",
                dir.trim_end_matches('/'),
                name = link_transfer_name(&source, recursive_copy)?
            );
            result.push(make_link(&source, vec![path], &cwd, symbolic, relative));
        }
        result.last_mut().unwrap().targets[1] = target(&dir, &cwd);
    } else if sources.len() == 1 {
        let source = &sources[0];
        result.push(make_link(
            source,
            vec![basename(source)?.into()],
            &cwd,
            symbolic,
            relative,
        ));
    } else {
        let dest = sources.pop().expect("at least two operands");
        let many = sources.len() > 1;
        if no_directory && many {
            return Err(
                "multiple link sources with -T; use a target folder or separate commands".into(),
            );
        }
        for source in sources {
            let mut places = Vec::new();
            if !many && (!dest.ends_with('/') || (program == "cp" && no_directory)) {
                places.push(dest.clone());
            }
            if !no_directory {
                match link_transfer_name(&source, recursive_copy) {
                    Ok(name) => places.push(format!("{}/{name}", dest.trim_end_matches('/'))),
                    // A directory cannot receive another entry named `.` or `..`.
                    // With an explicit destination, only the file form can run.
                    Err(_)
                        if !places.is_empty()
                            && matches!(
                                source.trim_end_matches('/').rsplit('/').next(),
                                Some("." | "..")
                            ) => {}
                    Err(why) => return Err(why),
                }
            }
            if places.is_empty() {
                return Err(
                    "a link destination ends in / with -T; name a file or remove -T".into(),
                );
            }
            result.push(make_link(&source, places, &cwd, symbolic, relative));
        }
        result.last_mut().unwrap().targets[1] = target(&dest, &cwd);
    }
    // Keep targets() in source-then-destination order for existing callers.
    if result.len() > 1 {
        let destination = result.last().unwrap().targets[1].clone();
        for link in &mut result {
            link.targets.truncate(1);
        }
        result.last_mut().unwrap().targets.push(destination);
    }
    Ok(result)
}

/// Files that discard what is written to them, or write to the terminal.
pub(crate) const DISCARDS: &[&str] = &["/dev/null", "/dev/stdout", "/dev/stderr"];

/// A command that sets a shell variable for later commands on the line: an
/// assignment-only command or a builtin such as `export` or `read`.
fn sets_shell_variable(cmd: &Command) -> bool {
    match skip_assignments(&cmd.words).first() {
        None => !cmd.words.is_empty(),
        Some(program) => program_name(program).is_ok_and(|name| {
            matches!(
                name,
                "export" | "declare" | "typeset" | "local" | "readonly" | "read"
            )
        }),
    }
}

/// The words of a command without its leading `NAME=value` assignments.
fn skip_assignments(words: &[Word]) -> &[Word] {
    let skip = words.iter().take_while(|w| w.assignment).count();
    &words[skip..]
}

fn git_assignment(word: &Word) -> bool {
    word.text
        .split_once('=')
        .is_some_and(|(name, _)| name.starts_with("GIT_"))
}

/// Explicit git environment settings can move the repository being checked.
/// Assignments on a command stay local; exports and assignment-only commands
/// remain possible settings for later commands, regardless of separators.
fn git_environment_redirect(commands: &[Command]) -> bool {
    let mut inherited = false;
    for cmd in commands {
        let program = skip_assignments(&cmd.words);
        if program.is_empty() {
            inherited |= cmd.words.iter().any(git_assignment);
        } else if program_name(&program[0]) == Ok("export") {
            inherited |= program[1..].iter().any(|word| {
                word.text
                    .split('=')
                    .next()
                    .is_some_and(|name| name.starts_with("GIT_"))
            });
        }
        let mut words = cmd.words.as_slice();
        let mut configured = inherited;
        loop {
            let program = skip_assignments(words);
            configured |= words[..words.len() - program.len()]
                .iter()
                .any(git_assignment);
            let Some(first) = program.first() else { break };
            let Ok(name) = program_name(first) else { break };
            if matches!(name, "git" | "git.exe") {
                if configured {
                    return true;
                }
                break;
            }
            if !matches!(
                name,
                "env"
                    | "command"
                    | "exec"
                    | "sudo"
                    | "nice"
                    | "timeout"
                    | "nohup"
                    | "stdbuf"
                    | "arch"
                    | "caffeinate"
            ) {
                break;
            }
            let args = &program[1..];
            words = wrapped_program(name, args);
            if name == "env" {
                configured |= args[..args.len() - words.len()].iter().any(git_assignment);
            }
        }
    }
    false
}

#[cfg(test)]
mod cd_tests {
    use super::*;

    #[test]
    fn cd_redirects_use_the_folders_before_the_change() {
        for command in [
            "cd src > a.rs && true",
            "cd src > a.rs; true",
            "cd src > a.rs || true",
        ] {
            let line = read(command, None).unwrap();
            let expected = vec![target("a.rs", &None)];
            assert_eq!(line.commands[0].redirects, expected, "{command}");
            assert_eq!(line.commands[0].targets, expected, "{command}");
            assert_eq!(line.targets(), expected, "{command}");
        }
        let line = read("cd src > x; echo > y", None).unwrap();
        assert_eq!(line.commands[0].redirects, vec![target("x", &None)]);
        assert_eq!(
            line.commands[1].redirects,
            vec![target("y", &None), target("y", &Some("src".into()))]
        );
        let line = read("cd a > r || echo > s", None).unwrap();
        assert_eq!(line.commands[0].redirects, vec![target("r", &None)]);
    }

    #[test]
    fn cdpath_assignments_make_bare_relative_cd_unknown() {
        for command in [
            "CDPATH=x cd src",
            "CDPATH+=x; cd src",
            "CDPATH=x; cd src/..",
            "cd src; CDPATH=x",
        ] {
            let why = read(command, None).unwrap_err();
            assert!(why.contains("CDPATH"), "{command}: {why}");
        }
    }

    #[test]
    fn explicit_relative_cd_does_not_search_cdpath() {
        for command in [
            "FOO=CDPATH cd src",
            "CDPATH=x; cd ../src",
            "CDPATH=x; cd ./src",
            "CDPATH=x; cd .",
            "CDPATH=x; cd ..",
            "CDPATH+=x; cd ./src",
        ] {
            assert!(read(command, None).is_ok(), "{command}");
        }
    }

    #[test]
    fn missing_cd_folders_are_unknown_only_with_a_real_root_and_no_earlier_command() {
        let scratch = adlc_conformance::fixture::Scratch::new(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            "cd-unit",
        )
        .unwrap();
        let root = scratch.path.canonicalize().unwrap();
        let root_text = root.to_str().unwrap();
        let error = read_checked("cd missing && true", None, Some(root_text)).unwrap_err();
        assert!(matches!(error, ReadError::Directory(why) if why.contains("CDPATH")));
        assert!(read_checked("mkdir missing && cd missing", None, Some(root_text)).is_ok());
        assert!(read_checked("true; cd missing", None, Some(root_text)).is_err());
        std::fs::create_dir(root.join("src")).unwrap();
        assert!(read_checked("cd src && true", None, Some(root_text)).is_ok());
        assert!(read_checked("cd missing", Some("src"), Some(root_text)).is_err());
        let absent_root = root.join("absent-root");
        assert!(read_checked("cd missing && true", None, absent_root.to_str()).is_ok());
    }
}

/// `rm` with only the options `-r`, `-R`, `-f`, `-v` and their long names (alone or in one
/// cluster), at least one operand, and every operand literal.
fn plain_rm(words: &[Word]) -> bool {
    if program_name(&words[0]) != Ok("rm") {
        return false;
    }
    let mut operands = 0;
    let mut options_end = false;
    for word in &words[1..] {
        if word.literal().is_err() || word.ansi_escape {
            return false;
        }
        let text = word.text.as_str();
        if !options_end && text == "--" {
            options_end = true;
        } else if !options_end && text.starts_with('-') {
            let known = match text.strip_prefix("--") {
                Some(long) => matches!(long, "recursive" | "force" | "verbose"),
                None => text.len() > 1 && text[1..].chars().all(|c| "rRfv".contains(c)),
            };
            if !known {
                return false;
            }
        } else {
            operands += 1;
        }
    }
    operands > 0
}

fn assignment_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The program a command word names. A path is allowed only for the system
/// folders; any other path may be a script that the agent wrote.
fn program_name(word: &Word) -> Result<&str, String> {
    // `[` is the test program, and a glob character to the tokeniser.
    if word.plain && word.text == "[" {
        return Ok("[");
    }
    let text = word.literal()?;
    match text.rsplit_once('/') {
        None => Ok(text),
        Some(("/bin" | "/usr/bin", name)) => Ok(name),
        Some(_) => Err(text.to_string()),
    }
}

pub(crate) fn cargo_program_name(name: &str) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    {
        name.eq_ignore_ascii_case("cargo") || name.eq_ignore_ascii_case("cargo.exe")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        name == "cargo" || name == "cargo.exe"
    }
}

fn normalized_program_name(name: &str) -> &str {
    if cargo_program_name(name) {
        "cargo"
    } else {
        name
    }
}

/// The directories after `cd arg`, from each of the directories before it.
fn change_directory(
    now: &Directories,
    args: &[Word],
    cdpath: bool,
    root: Option<&str>,
    mkdirs: &[Target],
) -> Result<Directories, ReadError> {
    let [arg] = args else {
        return Err("cd without exactly one folder".into());
    };
    let folder = arg.literal()?;
    if folder.is_empty() || folder.starts_with('-') {
        return Err("cd with an option or no folder".into());
    }
    let searches_cdpath = !folder.starts_with('/')
        && !has_drive(folder)
        && !matches!(folder, "." | "..")
        && !folder.starts_with("./")
        && !folder.starts_with("../");
    if searches_cdpath && cdpath {
        return Err(ReadError::Directory(format!(
            "cd to `{folder}` while the line sets CDPATH; write it as ./{folder}"
        )));
    }
    let disk_root = root.map(std::path::Path::new).filter(|root| root.is_dir());
    let mut next = Vec::new();
    for dir in now {
        if searches_cdpath
            && let Some(root) = disk_root
            && !disk_place(&root.join(dir.as_deref().unwrap_or("")).join(folder)).is_dir()
            && !earlier_mkdir_created(mkdirs, root, dir, folder)
        {
            return Err(ReadError::Directory(format!(
                "cd to `{folder}` may use inherited CDPATH because the folder does not exist here; write it as ./{folder}"
            )));
        }
        let moved = match dir {
            Some(dir) if !folder.starts_with('/') && !has_drive(folder) => {
                format!("{dir}/{folder}")
            }
            _ => folder.to_string(),
        };
        union(&mut next, &[Some(moved)]);
    }
    Ok(next)
}

/// The place on disk that a joined folder names. A `cd` folder is text joined with `/`.
/// On Windows a `\\?\` path reads `/` as part of a name, so the joined text there gets
/// `\` separators, as every other Windows path reads it.
fn disk_place(path: &std::path::Path) -> std::path::PathBuf {
    if cfg!(windows)
        && let Some(native) = path.to_str().and_then(crate::verbatim::with_backslashes)
    {
        return native.into();
    }
    path.to_path_buf()
}

fn plain_mkdir_operands(command: &Command) -> Option<&[Word]> {
    if matches!(command.before, Some(Sep::Or | Sep::Pipe | Sep::Background)) {
        return None;
    }
    let (program, mut args) = command.words.split_first()?;
    if !program.plain || program.text != "mkdir" {
        return None;
    }
    if args
        .first()
        .is_some_and(|word| word.plain && word.text == "-p")
    {
        args = &args[1..];
    }
    (!args.is_empty()
        && args.iter().all(|word| {
            word.literal().is_ok() && !word.text.is_empty() && !word.text.starts_with('-')
        }))
    .then_some(args)
}

fn earlier_mkdir_created(
    mkdirs: &[Target],
    root: &std::path::Path,
    cwd: &Option<String>,
    folder: &str,
) -> bool {
    let Some(root) = root.to_str() else {
        return false;
    };
    let Ok(folders) = crate::resolve::resolve(root, cwd.as_deref(), folder) else {
        return false;
    };
    mkdirs.iter().any(|target| {
        let Ok(writes) = crate::resolve::resolve(root, target.cwd.as_deref(), &target.raw) else {
            return false;
        };
        writes.written == folders.written
    })
}

pub(crate) fn has_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes.get(2) != Some(&b':')
}

/// Used only after program_targets accepts this runner's subcommand.
fn is_runner(program: &str) -> bool {
    matches!(program, "cargo" | "npm" | "pnpm" | "yarn" | "go" | "pytest")
}

/// An install from the lockfile: `npm ci`, `pnpm install --frozen-lockfile`, or
/// `yarn install` with `--immutable` or `--frozen-lockfile`. These forms do not
/// rewrite the lockfile, so they count as runners.
fn lockfile_install(program: &str, args: &[Word]) -> bool {
    if args.iter().any(|word| word.literal().is_err())
        || args.iter().any(|word| {
            matches!(
                word.text.as_str(),
                "-g" | "--global" | "--no-frozen-lockfile"
            )
        })
    {
        return false;
    }
    let has = |flags: &[&str]| args.iter().any(|word| flags.contains(&word.text.as_str()));
    let first = args.first().map(|word| word.text.as_str());
    match program {
        "npm" => first == Some("ci"),
        "pnpm" => first == Some("install") && has(&["--frozen-lockfile"]),
        "yarn" => first == Some("install") && has(&["--immutable", "--frozen-lockfile"]),
        _ => false,
    }
}

/// Cargo's global options precede its subcommand, and some consume a value.
fn cargo_subcommand(args: &[Word]) -> Option<&str> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--" {
            return words.next().map(|word| word.text.as_str());
        }
        if matches!(text, "-C" | "-Z" | "--config" | "--color") {
            words.next();
        } else if !text.starts_with(['+', '-']) {
            return Some(text);
        }
    }
    None
}

/// Cargo subcommands that write only their build output, such as `target/`.
const CARGO_READ_ONLY: &[&str] = &[
    "bench",
    "b",
    "build",
    "c",
    "check",
    "clippy",
    "d",
    "doc",
    "fmt",
    "help",
    "locate-project",
    "metadata",
    "pkgid",
    "r",
    "read-manifest",
    "run",
    "t",
    "test",
    "tree",
    "verify-project",
    "version",
];

/// Whether a Cargo command may edit files other than its build output. The
/// words are its leading assignments and the arguments after the program. Only the forms that [`CARGO_READ_ONLY`] names pass:
/// `fmt` needs `--check`, and no form may take `--fix`. An alias can shadow
/// `fmt` or `clippy`, so `--config` and `CARGO_ALIAS_` assignments do not pass.
fn cargo_may_edit(before: &[Word], args: &[Word]) -> bool {
    let alias = |word: &Word| word.text.to_ascii_uppercase().contains("CARGO_ALIAS_");
    if before.iter().any(alias)
        || args
            .iter()
            .any(|word| word.literal().is_err() || word.text.starts_with("--config"))
    {
        return true;
    }
    if before.iter().any(snapshot_or_target_assignment)
        || args.iter().any(|word| word.text == "--bless")
        || cargo_target_dir_may_edit(args)
    {
        return true;
    }
    let Some(sub) = cargo_subcommand(args) else {
        // `cargo`, `cargo --version` and `cargo --list` only print.
        return false;
    };
    if !CARGO_READ_ONLY.contains(&sub) {
        return true;
    }
    let has = |prefix: &str| args.iter().any(|word| word.text.starts_with(prefix));
    has("--fix")
        || has("--out-dir")
        || has("--artifact-dir")
        || (sub == "fmt" && (!args.iter().any(|word| word.text == "--check") || has("--emit")))
}

/// Whether an assignment makes a test run rewrite snapshot files, or points
/// the build output at a folder other than `target/`.
fn snapshot_or_target_assignment(word: &Word) -> bool {
    let Some((name, value)) = word.text.split_once('=') else {
        return false;
    };
    match name {
        "INSTA_UPDATE" => value != "no",
        "TRYBUILD" | "UPDATE_EXPECT" => true,
        "CARGO_TARGET_DIR" | "CARGO_BUILD_TARGET_DIR" => !target_folder(value),
        _ => false,
    }
}

/// Whether a `--target-dir` option names a folder other than `target/` and its
/// subfolders. An option with no value counts as one.
fn cargo_target_dir_may_edit(args: &[Word]) -> bool {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--target-dir" {
            if !words.next().is_some_and(|value| target_folder(&value.text)) {
                return true;
            }
        } else if let Some(value) = text.strip_prefix("--target-dir=")
            && !target_folder(value)
        {
            return true;
        }
    }
    false
}

/// Whether a relative path stays inside `target/`.
fn target_folder(path: &str) -> bool {
    let path = path.strip_prefix("./").unwrap_or(path);
    let Some(rest) = path.strip_prefix("target") else {
        return false;
    };
    (rest.is_empty() || rest.starts_with('/'))
        && !rest
            .split('/')
            .skip(1)
            .any(|part| part == ".." || part == ".")
        && !rest.contains('\\')
}

#[cfg(test)]
mod runner_tests {
    use super::{has_cargo_command, read_checked};

    #[test]
    fn unwrapped_cargo_commands_include_shell_segments_and_wrappers() {
        for command in [
            "cargo test --offline",
            "cargo test --offline && true",
            "cargo test --offline | tail -3",
            "RUST_BACKTRACE=1 cargo test --offline",
            "'/toolchain/bin/cargo' test --offline",
            "env RUST_BACKTRACE=1 cargo test --offline",
            "nice -n 10 cargo --color auto test",
            "time -p cargo test --offline",
            "xcrun --sdk macosx cargo test --offline",
            "cargo check",
            "cargo fmt",
            "cargo --config alias.t=\"test\" t --offline",
        ] {
            assert!(has_cargo_command(command), "{command}");
        }
        for command in [
            "echo cargo test",
            "cargo-wrapper /toolchain/bin/cargo test --offline",
        ] {
            assert!(!has_cargo_command(command), "{command}");
        }
    }

    #[test]
    fn cargo_runners_mark_forms_that_may_edit_files() {
        let may_edit = |command: &str| {
            let line = read_checked(command, None, None).unwrap();
            line.commands[0].runner.as_ref().unwrap().cargo_may_edit
        };
        for command in [
            "cargo fmt",
            "cargo fmt -- tests/frozen.rs",
            "cargo fmt --check -- --emit files",
            "cargo fix",
            "cargo clippy --fix",
            "cargo clippy --fix=yes",
            "cargo add serde",
            "cargo update",
            "cargo remove serde",
            "cargo clean",
            "cargo sort-deps",
            "cargo --config alias.clippy=fix clippy",
            "cargo --config=alias.clippy=fix clippy",
            "CARGO_ALIAS_CLIPPY=fix cargo clippy",
            "cargo build -Z unstable-options --out-dir out",
            "cargo.exe fmt",
            "INSTA_UPDATE=always cargo test",
            "INSTA_UPDATE=new cargo test",
            "TRYBUILD=overwrite cargo test",
            "UPDATE_EXPECT=1 cargo test",
            "cargo test -- --bless",
            "cargo test --bless",
            "cargo test --target-dir src",
            "cargo test --target-dir=src",
            "cargo test --target-dir",
            "cargo test --target-dir target/../src",
            "cargo test --target-dir targets",
            "CARGO_TARGET_DIR=src cargo build",
            "CARGO_BUILD_TARGET_DIR=src cargo build",
            "CARGO_TARGET_DIR= cargo build",
        ] {
            assert!(may_edit(command), "{command}");
        }
        for command in [
            "cargo fmt --check",
            "cargo fmt -- --check",
            "cargo +nightly fmt --all --check",
            "cargo test",
            "cargo t --offline",
            "cargo clippy --all-targets -- -D warnings",
            "cargo -C sub check",
            "cargo --version",
            "RUST_BACKTRACE=1 cargo test",
            "INSTA_UPDATE=no cargo test",
            "cargo test --target-dir target/other",
            "cargo test --target-dir=target",
            "CARGO_TARGET_DIR=target/x cargo build",
        ] {
            assert!(!may_edit(command), "{command}");
        }
        let line = read_checked("npm test", None, None).unwrap();
        assert!(!line.commands[0].runner.as_ref().unwrap().cargo_may_edit);
    }

    #[test]
    fn cargo_exe_wrapper_keeps_cargo_config_path_checks() {
        let wrapped = r#"'/wrapper/cargo-test' '/toolchain/bin/cargo.exe' --config 'build.target-dir="build\u002f..\u002f..\u002foutside"' test"#;
        let inner = super::simple_command_after(wrapped, 1).unwrap();
        assert!(inner.starts_with("cargo '--config' "), "{inner}");
        let line = read_checked(&inner, None, None).unwrap();
        assert_eq!(line.commands[0].runner.as_ref().unwrap().program, "cargo");
        let direct =
            r#"cargo.exe --config 'build.target-dir="build\u002f..\u002f..\u002foutside"' test"#;
        let line = read_checked(direct, None, None).unwrap();
        assert_eq!(line.commands[0].runner.as_ref().unwrap().program, "cargo");
    }

    #[test]
    fn cargo_subcommands_follow_toolchains_and_leading_option_values() {
        for command in [
            "cargo login",
            "cargo logout",
            "cargo uninstall ripgrep",
            "cargo publish",
            "cargo owner",
            "cargo yank",
            "cargo --locked install ripgrep",
            "cargo +stable --color auto install ripgrep",
            "cargo -C src -Z unstable-options --config mode=fast --locked publish",
            "cargo --config=mode=fast --color=auto uninstall ripgrep",
            "cargo -- login",
        ] {
            assert!(read_checked(command, None, None).is_err(), "{command}");
        }
        for command in [
            "cargo +stable --locked build",
            "cargo --color auto test",
            "cargo --config install test",
            "cargo -C install -Z publish build",
            "cargo test install",
            "cargo --color=auto build",
        ] {
            let line = read_checked(command, None, None).unwrap();
            assert!(line.commands[0].runner.is_some(), "{command}");
        }
    }

    #[test]
    fn runner_commands_record_words_and_folders() {
        let line = read_checked(
            "cd src && CARGO_TARGET_DIR=target/x cargo run -- ../x",
            Some("sub"),
            None,
        )
        .unwrap();
        assert!(line.commands[0].runner.is_none());
        let runner = line.commands[1].runner.as_ref().unwrap();
        assert_eq!(
            runner.words,
            ["CARGO_TARGET_DIR=target/x", "cargo", "run", "--", "../x"]
        );
        assert_eq!(runner.folders, [Some("sub/src".into())]);

        let line = read_checked("cd src; cargo build", None, None).unwrap();
        let runner = line.commands[1].runner.as_ref().unwrap();
        assert_eq!(runner.folders, [None, Some("src".into())]);
        for command in [
            "cargo build",
            "cargo +stable test",
            "npm test",
            "pnpm run build",
            "yarn test",
            "go test ./...",
            "pytest -q",
        ] {
            let line = read_checked(command, None, None).unwrap();
            let runner = line.commands[0].runner.as_ref().unwrap();
            assert_eq!(runner.words.join(" "), command);
            assert_eq!(runner.folders, [None]);
        }
        for command in ["touch src/x", "cat ../x", "git status"] {
            let line = read_checked(command, None, None).unwrap();
            assert!(line.commands.iter().all(|cmd| cmd.runner.is_none()));
        }
        for command in [
            "cargo install x",
            "npm install x",
            "go build",
            "env cargo build",
        ] {
            assert!(read_checked(command, None, None).is_err(), "{command}");
        }
    }

    #[test]
    fn lockfile_installs_are_runners() {
        for command in [
            "npm ci",
            "npm ci --ignore-scripts --no-audit --no-fund",
            "pnpm install --frozen-lockfile",
            "yarn install --immutable",
            "yarn install --frozen-lockfile",
        ] {
            let line = read_checked(command, None, None).unwrap();
            let runner = line.commands[0].runner.as_ref().unwrap();
            assert_eq!(runner.words.join(" "), command);
        }
        for command in [
            "npm install",
            "npm ci -g",
            "npm ci --global",
            "npm ci $FLAGS",
            "pnpm install",
            "pnpm install --frozen-lockfile -g",
            "pnpm install --frozen-lockfile --no-frozen-lockfile",
            "pnpm add x --frozen-lockfile",
            "yarn install",
            "yarn add x --immutable",
        ] {
            assert!(read_checked(command, None, None).is_err(), "{command}");
        }
    }
}

#[cfg(test)]
mod unlisted_tests {
    use super::{plain_unlisted_line, program_path_as_name};

    #[test]
    fn program_path_as_name_renames_only_a_literal_first_path() {
        for (command, named) in [
            ("~/tools/slot.sh cargo test", "slot.sh cargo test"),
            ("  /opt/x/run --fast", "run --fast"),
            ("/usr/bin/git stash", "git stash"),
            ("~/tools/slot.sh", "slot.sh"),
        ] {
            assert_eq!(program_path_as_name(command).as_deref(), Some(named));
        }
        for command in [
            "slot.sh cargo test",
            "./scripts/x.sh",
            "$HOME/x.sh",
            "~user/x.sh",
            "\"/opt/x\" y",
            "/opt/$X/run",
            "/opt/x/ y",
            "/opt/x/.. y",
            "~/",
        ] {
            assert_eq!(program_path_as_name(command), None, "{command}");
        }
    }

    #[test]
    fn plain_unlisted_line_counts_only_plain_calls() {
        let line = plain_unlisted_line("make test", None, "/work/repo").unwrap();
        assert_eq!(line.unlisted, 1);
        assert!(!line.unread);
        for command in [
            "cargo test",
            "git stash",
            "env make",
            "bash -c x",
            "make > \"$OUT\"",
            "make $(x)",
        ] {
            assert!(
                plain_unlisted_line(command, None, "/work/repo").is_none(),
                "{command}"
            );
        }
    }

    #[test]
    fn plain_unlisted_line_keeps_known_targets() {
        let line =
            plain_unlisted_line("make gen > out.txt && touch a b", None, "/work/repo").unwrap();
        let targets: Vec<_> = line
            .commands
            .iter()
            .flat_map(|command| &command.targets)
            .map(|target| target.raw.as_str())
            .collect();
        assert_eq!(targets, ["out.txt", "a", "b"]);
    }
}

#[cfg(test)]
mod gh_tests {
    use super::*;

    #[test]
    fn here_document_data_goes_only_to_plain_cat_or_tee() {
        for command in [
            "cat > a.md <<'EOF'\nadlc-next approve\nEOF",
            "cat >> notes/A.TXT <<\"EOF\"\nrefs/adlc/x\nEOF",
            "cat > a.txt <<'EOF'\nrefs/adlc/$x\nEOF",
            "tee -a a.md b.txt <<'EOF' >/dev/null\nrefs/adlc/x\nEOF",
            "cat > a.md <<-_E1\n\trefs/adlc/x\n\t_E1\n",
            "cat > a.md <<'EOF'\nNotes in Unicode: é – ✓ refs/adlc/x\nEOF",
        ] {
            assert!(heredoc_data_commands(command).is_some(), "{command}");
        }
        for command in [
            "cat > a",
            "cat > a.md <<'EOF'\nx\nEOF\nls",
            "((cat<<EOF ))\nx\nEOF",
            "cat >/dev/null <<$'EOF'\nx\nEOF",
            "cat > a.md <<'E\\OF'\nx\nE\\OF",
            "cat > a.md <<E\\OF\nx\nEOF",
            "cat > a.md <<'E'OF\nx\nEOF",
            "cat > a.md <<1EOF\nx\n1EOF",
            "cat() { sh; }; cat <<'EOF'\nx\nEOF",
            "cat <<< __ADLC_HEREDOC >a.md #<<'EOF'\nx\n(\nEOF",
            "cat <__ADLC_HEREDOC #<<'EOF'\nx\n`\nEOF",
            "cat > a.md <<'EOF' # note\nx\nEOF",
            "cat > 'a#.md' <<'EOF'\nx\nEOF",
            "cat > a.json <<'EOF'\nx\nEOF",
            "cat <<'EOF'\nx\nEOF",
            "cat <<'EOF' >/dev/null\nx\nEOF",
            "tee <<'EOF' >/dev/null\nx\nEOF",
            "cat > .claude/a.md <<'EOF'\nx\nEOF",
            "cat > docs/../.git/a.txt <<'EOF'\nx\nEOF",
            "cat <<A <<'B' > a.md\nA\r\n$(x)\nA\nB\n",
            "cat > a.md <<'EOF'\nx\r\nEOF",
            "cat <<EOF\u{a0} > a.md\nx\nEOF\u{a0}\nadlc-next approve\nEOF",
            "cat <<'EOF'\u{c} > a.md\nx\nEOF\u{c}\nx\nEOF",
            "cat <<EOF\u{b}\nx\nEOF\u{b}\nx\nEOF",
            "cat > a.md <<EOF\r\nx\nEOF",
            "cat > a <<'EOF'\nx\nEOF",
            "cat > a.sh <<'EOF'\nx\nEOF",
            "cat > .md <<'EOF'\nx\nEOF",
            "cat > a.md.sh <<'EOF'\nx\nEOF",
            "cat > '/dev/null' <<'EOF'\nx\nEOF",
            "tee a.sh <<'EOF'\nx\nEOF",
            "tee -p a.md <<'EOF'\nx\nEOF",
            "tee a.md > b.sh <<'EOF'\nx\nEOF",
            "cat > a.md 2> b <<'EOF'\nx\nEOF",
            "cat > a <<EOF\n$(x)\nEOF",
            "cat > a <<EOF\nrefs/adlc/\\x\nEOF",
            "cat <<'EOF' | tee a\nx\nEOF",
            "sh <<'EOF'\nx\nEOF",
            "FOO=1 cat > a <<'EOF'\nx\nEOF",
            "cat > $A <<'EOF'\nx\nEOF",
            "cat > a <<'EOF'\nx\nEOF\ngit update-ref refs/adlc/x HEAD",
            "cat > a <<'EOF' && echo $(date)\nx\nEOF",
            "cat <<'A' <<'B' > a\nx\nA\ny\nB",
        ] {
            assert!(heredoc_data_commands(command).is_none(), "{command}");
        }
    }

    /// What `targets` gives a `gh` command line.
    #[derive(Debug)]
    enum Gh {
        /// Known, with no local target.
        Nothing,
        /// Known, with at least one local target.
        Local,
        Unknown,
    }

    #[test]
    fn gh_commands_write_nothing_only_in_their_read_forms() {
        use Gh::*;
        let groups: &[(&str, Gh, &[&str])] = &[
            ("pull request reads", Nothing, &["gh pr view", "gh pr list"]),
            (
                "issue reads",
                Nothing,
                &["gh issue view 7 --comments", "gh issue list --state open"],
            ),
            (
                "issue filing and changes",
                Nothing,
                &[
                    "gh issue create --title T",
                    "gh issue create --repo o/r --title t --body-file /tmp/issue1.md",
                    "gh issue comment 7 --body x",
                    "gh issue edit 7 --body x",
                ],
            ),
            (
                "API reads of one issue or pull request",
                Nothing,
                &["gh api repos/o/r/issues/7", "gh api repos/o/r/pulls/7"],
            ),
            (
                "redirects still have local targets",
                Local,
                &[
                    "gh pr view 7 > x.md",
                    "gh issue view 7 > x.md",
                    "gh api repos/o/r/issues/7 > x.json",
                ],
            ),
            (
                "other gh commands",
                Unknown,
                &[
                    "gh",
                    "gh pr",
                    "gh pr merge 7",
                    "gh pr checkout 7",
                    "gh api -X PUT repos/x/y/merge",
                    "gh repo delete x",
                    "gh pr close 7",
                    "gh --repo x/y pr create",
                    "gh --hostname github.com pr view 7",
                    "gh pr --help create",
                    "gh prs create",
                    "gh pr $ACTION 7",
                    "gh $RESOURCE create",
                    "gh pr ready 7",
                    "gh pr comment 7 --body Description",
                    "gh pr create --title Title --body Description",
                    "gh pr edit 7 --body Description",
                    "gh pr reopen 7",
                    "COLOR=none gh pr status",
                    "PAGER=custom gh pr view 7",
                    "gh pr view 7 -e",
                    "gh pr view 7 --editor",
                    "gh pr view 7 -w",
                    "gh pr view 7 --web",
                    "gh pr view 7 && gh pr merge 7",
                ],
            ),
            (
                "other issue writes and browser flags",
                Unknown,
                &[
                    "gh issue",
                    "gh issue close 7",
                    "gh issue create --web",
                    "gh issue comment 7 -e",
                    "gh issue develop 7",
                    "gh issue view 7 --web",
                    "gh issue view 7 -w",
                    "gh issue $ACTION 7",
                    "PAGER=custom gh issue view 7",
                    "gh --repo x/y issue view 7",
                    "gh issues view 7",
                ],
            ),
            (
                "gh after an earlier assignment on the line",
                Unknown,
                &[
                    "PAGER=custom; gh pr view 7",
                    "PAGER=custom && gh pr view 7",
                    "export PAGER=custom; gh pr view 7",
                    "declare -x GH_REPO=other/repo; gh pr status",
                    "read GH_PAGER < /dev/null; gh issue view 7",
                ],
            ),
            (
                "other gh api forms",
                Unknown,
                &[
                    "gh api",
                    "gh api -X POST repos/o/r/issues/7/comments",
                    "gh api -X get repos/o/r/issues/7",
                    "gh api --method PATCH repos/o/r/issues/7",
                    "gh api --method=DELETE repos/o/r/issues/7",
                    "gh api -XPOST repos/o/r/issues/7",
                    "gh api -X",
                    "gh api repos/o/r/issues/7 -f x=y",
                    "gh api repos/o/r/issues/7 -F x=y",
                    "gh api repos/o/r/issues/7 --field x=y",
                    "gh api repos/o/r/issues/7 --raw-field x=y",
                    "gh api repos/o/r/issues/7 --input body.json",
                    "gh api repos/o/r/issues/7 --input=body.json",
                    "gh api graphql -f query=q",
                    "gh api graphql",
                    "gh api --hostname example.com repos/o/r/issues/7",
                    "gh --hostname example.com api repos/o/r/issues/7",
                    "gh api -H 'X-HTTP-Method-Override: PATCH' repos/o/r/issues/7",
                    "gh api -H 'Accept' repos/o/r/issues/7",
                    "gh api --cache 1h repos/o/r/issues/7",
                    "gh api -t '{{.title}}' repos/o/r/issues/7",
                    "gh api -i repos/o/r/issues/7",
                    "gh api -p squirrel-girl repos/o/r/issues/7",
                    "gh api --verbose repos/o/r/issues/7",
                    "gh api -- repos/o/r/issues/7",
                    "gh api repos/o/r/issues/7 repos/o/r/pulls/7",
                    "gh api repos/o/r/issues/",
                    "gh api repos/o/r/issues/7/",
                    "gh api 'repos/o/r/issues/7#x'",
                    "gh api repos/o/r/issues/7%2Fcomments",
                    "gh api repos/o/r%2Fx/issues/7",
                    "gh api repos/../r/issues/7",
                    "gh api repos/o/./issues/7",
                    "gh api repos/o/r/issues/../pulls/7/merge",
                    "gh api repos//r/issues/7",
                    "gh api //repos/o/r/issues/7",
                    "gh api https://api.github.com/repos/o/r/issues/7",
                    "gh api user",
                    "gh api 'repos/{owner}/{other}/issues/7'",
                    "gh api repos/$OWNER/r/issues/7",
                    "gh api repos/o/r/issues/$N",
                    "gh api repos/o/r/issues/7 --jq $FILTER",
                    "gh api repos/o/r/issues/7 --jq",
                    "GH_HOST=example.com gh api repos/o/r/issues/7",
                    "gh api repos/o/r/issues/7 --web",
                ],
            ),
        ];
        let mut failures = Vec::new();
        for (group, want, commands) in groups {
            for shell in *commands {
                let got = targets(shell, None);
                let ok = match (want, &got) {
                    (Nothing, ShellTargets::Known(paths)) => paths.is_empty(),
                    (Local, ShellTargets::Known(paths)) => !paths.is_empty(),
                    (Unknown, ShellTargets::Unknown { .. }) => true,
                    _ => false,
                };
                if !ok {
                    failures.push(format!("{group}: {shell}: {got:?}, want {want:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    fn step_targets(shell: &str, number: Option<u64>) -> ShellTargets {
        targets_for_step(shell, None, Some(PullRequest { number }))
    }

    #[test]
    fn pull_request_step_accepts_only_its_create_and_reopen_options() {
        for shell in [
            "gh pr create --head change --title Title --body Description",
            "gh pr create --draft --head=change --base main --title=Title --body-file notes.md",
            "gh pr create",
            "gh pr reopen",
            "gh pr reopen 7",
        ] {
            assert_eq!(
                step_targets(shell, None),
                ShellTargets::Known(vec![]),
                "{shell}"
            );
        }
        assert_eq!(
            step_targets("gh pr reopen 7", Some(7)),
            ShellTargets::Known(vec![])
        );
        for shell in [
            "gh pr create -R other/repo --head change --body Description",
            "gh pr create --repo other/repo --head change --body Description",
            "gh pr create --head change --body Description --reviewer someone",
            "gh pr create --head change --body Description --fill",
            "gh pr create --draft=false --head change --body Description",
            "gh pr create --head change --body Description extra",
            "gh pr create --head",
            "gh pr reopen 7 --comment Reason",
            "gh pr reopen --comment=Reason 7",
            "gh pr reopen 7 8",
            "gh pr reopen https://github.com/other/repo/pull/7",
            "gh pr reopen change",
            "gh pr reopen $NUMBER",
        ] {
            assert!(
                matches!(step_targets(shell, None), ShellTargets::Unknown { .. }),
                "{shell}"
            );
        }
        assert!(matches!(
            step_targets("gh pr reopen 8", Some(7)),
            ShellTargets::Unknown { .. }
        ));
        assert!(matches!(
            step_targets(
                "GH_REPO=other/repo; gh pr create --head change --body Description",
                None
            ),
            ShellTargets::Unknown { .. }
        ));
    }
}

/// The texts of the words when every word is literal.
fn literal_texts(words: &[Word]) -> Option<Vec<&str>> {
    words.iter().map(|word| word.literal().ok()).collect()
}

fn adlc_command_help(args: &[Word]) -> bool {
    matches!(args, [verb, flag]
        if verb.literal().is_ok_and(|text| !text.is_empty() && !text.starts_with('-'))
            && flag.literal() == Ok("--help"))
}

fn adlc_help_or_version(args: &[Word]) -> bool {
    args.iter().all(|word| word.literal().is_ok())
        && (adlc_command_help(args)
            || args.first().is_some_and(|word| {
                matches!(
                    word.text.as_str(),
                    "help" | "--help" | "-h" | "--version" | "-V"
                )
            }))
}

/// A program with a rule in the guard: `cd`, `pushd`, `popd`, the link commands, every program
/// with an arm in [`program_targets`] and the read-only programs. Any other
/// program is unlisted. Keep both lists in step.
fn listed_program(name: &str) -> bool {
    matches!(
        name,
        "cd" | "pushd"
            | "popd"
            | "ln"
            | "link"
            | "mklink"
            | "ditto"
            | "tee"
            | "touch"
            | "mkdir"
            | "rm"
            | "rmdir"
            | "truncate"
            | "chmod"
            | "chown"
            | "chgrp"
            | "setfacl"
            | "rsync"
            | "dd"
            | "cp"
            | "mv"
            | "install"
            | "sed"
            | "perl"
            | "git"
            | "gh"
            | "find"
            | "sort"
            | "uniq"
            | "rg"
            | "tree"
            | "cargo"
            | "npm"
            | "pnpm"
            | "yarn"
            | "go"
            | "pytest"
            | "adlc-next"
            | "xargs"
    ) || READ_ONLY.contains(&name)
}

/// Programs and shell words that run another command line, or change how
/// later commands run. A call to one of them is never a plain call.
const NOT_PLAIN: &[&str] = &[
    "env",
    "command",
    "builtin",
    "exec",
    "sudo",
    "doas",
    "nice",
    "timeout",
    "nohup",
    "xargs",
    "time",
    "xcrun",
    "script",
    "stdbuf",
    "arch",
    "caffeinate",
    "noglob",
    "nocorrect",
    "coproc",
    "eval",
    "source",
    ".",
    "export",
    "set",
    "shopt",
    "alias",
    "unalias",
    "declare",
    "typeset",
    "local",
    "readonly",
    "unset",
    "trap",
    "enable",
    "hash",
    "!",
    "if",
    "then",
    "elif",
    "else",
    "fi",
    "case",
    "esac",
    "for",
    "select",
    "while",
    "until",
    "do",
    "done",
    "function",
    "{",
    "}",
    "[[",
];

/// An unlisted program with a literal name or path and its arguments, with no
/// second command line hidden in it: no wrapper, no shell word, and no inline
/// code or code from standard input. `name` is the base name of the program.
fn plain_call(name: &str, program: &Word, args: &[Word]) -> bool {
    if !program.literal().is_ok_and(|text| !text.is_empty())
        || name.is_empty()
        || NOT_PLAIN.contains(&name)
    {
        return false;
    }
    match code_runner(name) {
        Some(kind) => {
            let (code, encoded) = inline_code(name, kind, args);
            code.is_empty() && !encoded && !stdin_code(name, kind, args)
        }
        None => true,
    }
}

/// What the program of a simple command writes, by its arguments.
/// Keep this list in step with [`listed_program`].
fn program_targets(
    words: &[Word],
    pull_request: Option<PullRequest>,
) -> Result<Vec<String>, String> {
    let program = normalized_program_name(program_name(&words[0])?);
    let args = &words[1..];
    match program {
        "tee" => operands(args, &[]),
        "touch" => operands(args, &["-d", "--date", "-r", "--reference", "-t"]),
        "mkdir" => operands(args, &["-m", "--mode"]),
        "rm" | "rmdir" => operands(args, &[]),
        "truncate" => operands(args, &["-s", "--size", "-r", "--reference"]),
        "chmod" | "chown" | "chgrp" => change_mode(args),
        "setfacl" => setfacl(args),
        "rsync" => rsync(args),
        "dd" => dd(args),
        "cp" | "mv" => with_target_directory(args, &["-S", "--suffix"]),
        "install" => with_target_directory(
            args,
            &[
                "-m", "--mode", "-o", "--owner", "-g", "--group", "-S", "--suffix",
            ],
        ),
        "sed" => in_place_editor(args, Editor::Sed),
        "perl" => in_place_editor(args, Editor::Perl),
        "git" => git(args),
        "gh" => gh_targets(args, pull_request),
        "find" => find(args),
        "sort" => sort(args),
        "uniq" => {
            let files = operands(
                args,
                &[
                    "-f",
                    "-s",
                    "-w",
                    "--skip-fields",
                    "--skip-chars",
                    "--check-chars",
                ],
            )?;
            if files.len() > 1 {
                Err("uniq with an output file".into())
            } else {
                Ok(Vec::new())
            }
        }
        "rg" => {
            let runs_program = args
                .iter()
                .any(|a| a.text.starts_with("--pre") || a.text.starts_with("--hostname-bin"));
            if runs_program {
                Err("rg with a program to run".into())
            } else {
                Ok(Vec::new())
            }
        }
        "cargo" => match cargo_subcommand(args) {
            Some(
                sub @ ("install" | "binstall" | "uninstall" | "login" | "logout" | "publish"
                | "owner" | "yank"),
            ) => Err(format!("cargo {sub}")),
            _ => Ok(Vec::new()),
        },
        "npm" | "pnpm" | "yarn" => match args.first() {
            Some(a) if a.text == "test" || a.text == "run" => Ok(Vec::new()),
            Some(_) if lockfile_install(program, args) => Ok(Vec::new()),
            _ => Err(format!("{program} with a command that is not test or run")),
        },
        "go" => match args.first() {
            Some(a) if a.text == "test" => Ok(Vec::new()),
            _ => Err("go with a command that is not test".into()),
        },
        "pytest" => Ok(Vec::new()),
        // These forms exit before eval setup or any run action.
        "adlc-next" if adlc_next_reads(args) => Ok(Vec::new()),
        "xargs" if xargs_inner(args).is_some() => Ok(Vec::new()),
        read_only if READ_ONLY.contains(&read_only) => Ok(Vec::new()),
        "date" if literal_texts(args).is_some_and(|texts| date_reads(&texts)) => Ok(Vec::new()),
        "awk" if literal_texts(args).is_some_and(|texts| awk_reads(&texts)) => Ok(Vec::new()),
        "jq" if literal_texts(args).is_some_and(|texts| jq_reads(&texts)) => Ok(Vec::new()),
        "python3" | "python" | "node" | "tree"
            if literal_texts(args).is_some_and(|texts| reads_only(program, &texts)) =>
        {
            Ok(Vec::new())
        }
        other => Err(other.to_string()),
    }
}

fn gh_targets(args: &[Word], pull_request: Option<PullRequest>) -> Result<Vec<String>, String> {
    let unknown = || {
        "gh with a command that is not a read of an issue or a pull request, or an open of a pull request"
            .to_string()
    };
    if args.iter().any(|arg| {
        let option = arg.text.split('=').next().unwrap_or_default();
        matches!(option, "--editor" | "--web")
            || (option.starts_with('-')
                && !option.starts_with("--")
                && option[1..].contains(['e', 'w']))
    }) {
        return Err(unknown());
    }
    if args.first().is_some_and(|group| group.text == "api") {
        return gh_api_read(&args[1..]).ok_or_else(unknown);
    }
    let [group, command, rest @ ..] = args else {
        return Err(unknown());
    };
    // Filing and changing issues touches no file of the worktree and no run record: it is
    // work outside the run that the person can ask for in the run's own chat.
    if group.text == "issue" {
        return match command.text.as_str() {
            "view" | "list" | "status" | "create" | "comment" | "edit" => Ok(Vec::new()),
            _ => Err(unknown()),
        };
    }
    // CI runs and the repository's own page: reads only.
    if group.text == "run" {
        return match command.text.as_str() {
            "view" | "list" | "watch" => Ok(Vec::new()),
            _ => Err(unknown()),
        };
    }
    if group.text == "repo" {
        return match command.text.as_str() {
            "view" => Ok(Vec::new()),
            _ => Err(unknown()),
        };
    }
    if group.text != "pr" {
        return Err(unknown());
    }
    let is_run_number = |arg: &Word| {
        pull_request.and_then(|pr| pr.number).is_some_and(|number| {
            arg.literal().is_ok_and(|text| {
                text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u64>() == Ok(number)
            })
        })
    };
    match command.text.as_str() {
        "view" | "list" | "status" | "diff" | "checks" => Ok(Vec::new()),
        // Only the options the step names: no other repository, no reviewers.
        "create" if pull_request.is_some() => {
            let mut args = rest.iter();
            while let Some(arg) = args.next() {
                let (option, inline) = arg
                    .text
                    .split_once('=')
                    .map_or((arg.text.as_str(), false), |(key, _)| (key, true));
                let allowed = match option {
                    "--draft" => !inline,
                    "--head" | "--base" | "--title" | "--body" | "--body-file" => {
                        inline || args.next().is_some()
                    }
                    _ => false,
                };
                if !allowed {
                    return Err(unknown());
                }
            }
            Ok(Vec::new())
        }
        // At most one literal number and no option, such as `--comment`.
        "reopen" if pull_request.is_some() => match rest {
            [] => Ok(Vec::new()),
            [number]
                if number.literal().is_ok_and(|text| {
                    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
                }) && (pull_request.and_then(|pr| pr.number).is_none()
                    || is_run_number(number)) =>
            {
                Ok(Vec::new())
            }
            _ => Err(unknown()),
        },
        "ready"
            if pull_request.is_some()
                && (rest.is_empty() || matches!(rest, [number] if is_run_number(number))) =>
        {
            Ok(Vec::new())
        }
        // Without a team review draft, keep the pull-request step's edit rule.
        "edit" if pull_request.is_some_and(|pr| pr.number.is_none()) => {
            let mut args = rest.iter();
            while let Some(arg) = args.next() {
                if !arg.text.starts_with('-') {
                    continue;
                }
                let (option, inline) = arg
                    .text
                    .split_once('=')
                    .map_or((arg.text.as_str(), false), |(key, _)| (key, true));
                if !matches!(option, "--title" | "--body" | "--body-file")
                    || (!inline && args.next().is_none())
                {
                    return Err(unknown());
                }
            }
            Ok(Vec::new())
        }
        "edit" if pull_request.is_some() => {
            let mut args = rest.iter();
            let mut has_number = false;
            while let Some(arg) = args.next() {
                let text = arg.literal().map_err(|_| unknown())?;
                if !text.starts_with('-') {
                    if has_number || !is_run_number(arg) {
                        return Err(unknown());
                    }
                    has_number = true;
                    continue;
                }
                let (option, inline) = text
                    .split_once('=')
                    .map_or((text, false), |(key, _)| (key, true));
                if !matches!(option, "--title" | "--body" | "--body-file")
                    || (!inline && args.next().is_none_or(|value| value.literal().is_err()))
                {
                    return Err(unknown());
                }
            }
            Ok(Vec::new())
        }
        _ => Err(unknown()),
    }
}

/// `gh api` arguments that only read one issue or pull request, or its
/// comments, with a `GET`. Any other argument, a field or input option, another
/// method, `graphql` and any other endpoint give `None`. The output options
/// change only what is printed.
fn gh_api_read(args: &[Word]) -> Option<Vec<String>> {
    let mut endpoint = None;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.literal().ok()?;
        if !text.starts_with('-') {
            if endpoint.replace(text).is_some() {
                return None;
            }
            continue;
        }
        if text == "--paginate" {
            continue;
        }
        let (option, value) = match text.split_once('=') {
            Some((option, value)) if option.starts_with("--") => (option, value),
            Some(_) => return None,
            None if matches!(text, "-X" | "--method" | "-H" | "--header" | "-q" | "--jq") => {
                (text, words.next()?.literal().ok()?)
            }
            None => return None,
        };
        let allowed = match option {
            "-X" | "--method" => value == "GET",
            "-H" | "--header" => accept_header(value),
            "-q" | "--jq" => true,
            _ => false,
        };
        if !allowed {
            return None;
        }
    }
    gh_api_read_endpoint(endpoint?).then(Vec::new)
}

/// An `Accept` header on one line. Other headers, such as a method override,
/// could change what the request does.
fn accept_header(value: &str) -> bool {
    value.split_once(':').is_some_and(|(name, rest)| {
        name.eq_ignore_ascii_case("accept") && !rest.contains(['\r', '\n'])
    })
}

/// A read of the repository: `repos/OWNER/REPO` with any number of plain name or number
/// parts after it, and an optional query. The owner and repository are plain names or the
/// `{owner}` and `{repo}` placeholders. No fragment, escape, dot segment or empty segment is
/// accepted, and the query holds only plain characters. A `GET` of such a path changes
/// nothing on the server.
fn gh_api_read_endpoint(endpoint: &str) -> bool {
    let path = endpoint.strip_prefix('/').unwrap_or(endpoint);
    let (path, query) = match path.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (path, None),
    };
    if query.is_some_and(|query| {
        !query
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-=&,:%+".contains(&b))
    }) {
        return false;
    }
    let name = |part: &str, placeholder: &str| {
        part == placeholder
            || (!part.is_empty()
                && !part.bytes().all(|b| b == b'.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    };
    match path.split('/').collect::<Vec<_>>().as_slice() {
        ["repos", owner, repo, tail @ ..] => {
            name(owner, "{owner}")
                && name(repo, "{repo}")
                && tail.iter().all(|part| {
                    !part.is_empty() && !part.bytes().all(|b| b == b'.') && name(part, "")
                })
        }
        _ => false,
    }
}

/// The words that are not options. `valued` lists the options that take the
/// next word as their value. After `--` every word is an operand.
fn operands(args: &[Word], valued: &[&str]) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut words = args.iter();
    let mut options_end = false;
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if !options_end && text == "--" {
            options_end = true;
        } else if !options_end && text.len() > 1 && text.starts_with('-') {
            if valued.contains(&text) {
                words.next();
            }
        } else {
            found.push(word.literal()?.to_string());
        }
    }
    Ok(found)
}

/// `chmod MODE FILE…` and `chown OWNER FILE…`: the first operand is not a
/// path. A mode such as `-x` looks like an option, so only the known flags are
/// skipped before it.
fn change_mode(args: &[Word]) -> Result<Vec<String>, String> {
    const LONG_FLAGS: &[&str] = &[
        "--recursive",
        "--verbose",
        "--changes",
        "--silent",
        "--quiet",
        "--no-dereference",
        "--dereference",
        "--preserve-root",
        "--no-preserve-root",
    ];
    let is_flag = |text: &str| {
        LONG_FLAGS.contains(&text)
            || (text.len() > 1
                && text.starts_with('-')
                && !text.starts_with("--")
                && text[1..].chars().all(|c| "RfvchHLP".contains(c)))
    };
    let mut found = Vec::new();
    let mut mode_seen = false;
    let mut options_end = false;
    for word in args {
        if !options_end && word.text == "--" {
            options_end = true;
        } else if !options_end && is_flag(&word.text) {
            // A flag.
        } else if !mode_seen {
            mode_seen = true;
        } else {
            found.push(word.literal()?.to_string());
        }
    }
    Ok(found)
}

/// `setfacl`: every operand is a file whose access list changes. An option
/// that is not known, such as `--restore`, which names its files in a file,
/// gives an error.
fn setfacl(args: &[Word]) -> Result<Vec<String>, String> {
    const LONG_FLAGS: &[&str] = &[
        "--remove-all",
        "--remove-default",
        "--no-mask",
        "--mask",
        "--default",
        "--recursive",
        "--logical",
        "--physical",
        "--test",
    ];
    const LONG_VALUED: &[&str] = &[
        "--modify",
        "--modify-file",
        "--remove",
        "--remove-file",
        "--set",
        "--set-file",
    ];
    let mut found = Vec::new();
    let mut words = args.iter();
    let mut options_end = false;
    while let Some(word) = words.next() {
        let text = word.literal()?;
        if options_end || text == "-" || !text.starts_with('-') {
            found.push(text.to_string());
        } else if text == "--" {
            options_end = true;
        } else if let Some(long) = text.strip_prefix("--") {
            let option = format!("--{}", long.split('=').next().unwrap_or_default());
            if LONG_VALUED.contains(&option.as_str()) {
                if !text.contains('=') && words.next().is_none() {
                    return Err(format!("setfacl {option} without a value"));
                }
            } else if text.contains('=') || !LONG_FLAGS.contains(&text) {
                return Err(format!("setfacl {option}"));
            }
        } else {
            let flags = &text[1..];
            for (at, flag) in flags.char_indices() {
                if "mxMX".contains(flag) {
                    if at + 1 == flags.len() && words.next().is_none() {
                        return Err(format!("setfacl -{flag} without a value"));
                    }
                    break;
                }
                if !"bkndRLPvh".contains(flag) {
                    return Err(format!("setfacl -{flag}"));
                }
            }
        }
    }
    Ok(found)
}

/// Whether an `rsync` operand names a remote place: `host:path`, `host::module`
/// or an `rsync://` URL.
fn rsync_remote(text: &str) -> bool {
    text.starts_with("rsync://")
        || text
            .find(':')
            .is_some_and(|colon| !text[..colon].contains('/'))
}

/// `rsync`: the destination, the last operand, is written. A `--delete*` flag
/// removes entries below it. `--remove-source-files` removes the sources too.
/// The backup, partial, temporary, log and batch places are written.
/// Remote places, options that run a program and unknown options give an
/// error.
fn rsync(args: &[Word]) -> Result<Vec<String>, String> {
    const SHORT_FLAGS: &str = "vqcarRbulLkKHpEAXogDtUNOJSnWxCyzhPiFm0s8dI46";
    const LONG_FLAGS: &[&str] = &[
        "verbose",
        "quiet",
        "checksum",
        "archive",
        "recursive",
        "relative",
        "backup",
        "update",
        "links",
        "copy-links",
        "copy-unsafe-links",
        "safe-links",
        "munge-links",
        "copy-dirlinks",
        "keep-dirlinks",
        "hard-links",
        "perms",
        "executability",
        "acls",
        "xattrs",
        "owner",
        "group",
        "devices",
        "specials",
        "times",
        "atimes",
        "crtimes",
        "omit-dir-times",
        "omit-link-times",
        "super",
        "fake-super",
        "sparse",
        "preallocate",
        "dry-run",
        "whole-file",
        "one-file-system",
        "existing",
        "ignore-non-existing",
        "ignore-existing",
        "remove-source-files",
        "delete",
        "del",
        "delete-before",
        "delete-during",
        "delete-delay",
        "delete-after",
        "delete-excluded",
        "ignore-missing-args",
        "delete-missing-args",
        "ignore-errors",
        "force",
        "partial",
        "delay-updates",
        "prune-empty-dirs",
        "numeric-ids",
        "ignore-times",
        "size-only",
        "compress",
        "cvs-exclude",
        "from0",
        "secluded-args",
        "protect-args",
        "trust-sender",
        "human-readable",
        "progress",
        "itemize-changes",
        "stats",
        "8-bit-output",
        "list-only",
        "no-motd",
        "inplace",
        "append",
        "append-verify",
        "dirs",
        "mkpath",
        "implied-dirs",
        "fuzzy",
        "old-dirs",
        "old-d",
        "open-noatime",
        "msgs2stderr",
        "ipv4",
        "ipv6",
        "blocking-io",
        "write-devices",
        "fsync",
        "copy-devices",
        "old-args",
        "motd",
    ];
    const LONG_VALUED: &[&str] = &[
        "exclude",
        "include",
        "filter",
        "exclude-from",
        "include-from",
        "files-from",
        "chmod",
        "chown",
        "usermap",
        "groupmap",
        "max-delete",
        "max-size",
        "min-size",
        "block-size",
        "timeout",
        "contimeout",
        "modify-window",
        "suffix",
        "iconv",
        "checksum-choice",
        "cc",
        "compress-choice",
        "zc",
        "compress-level",
        "zl",
        "skip-compress",
        "bwlimit",
        "stop-after",
        "stop-at",
        "time-limit",
        "info",
        "debug",
        "out-format",
        "log-file-format",
        "protocol",
        "checksum-seed",
        "compare-dest",
        "copy-dest",
        "link-dest",
        "password-file",
        "port",
        "address",
        "sockopts",
        "outbuf",
        "max-alloc",
        "stderr",
    ];
    // Relative places below the destination, and places from the working folder.
    const DEST_PLACES: &[&str] = &["backup-dir", "partial-dir", "temp-dir"];
    const PLACES: &[&str] = &["log-file", "write-batch", "only-write-batch"];
    let mut operands = Vec::new();
    let mut dest_places = Vec::new();
    let mut places = Vec::new();
    let mut remove_sources = false;
    let mut words = args.iter();
    let mut options_end = false;
    while let Some(word) = words.next() {
        let text = word.literal()?;
        if options_end || text == "-" || !text.starts_with('-') {
            operands.push(text.to_string());
            continue;
        }
        if text == "--" {
            options_end = true;
            continue;
        }
        if let Some(long) = text.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            let valued = LONG_VALUED.contains(&name)
                || DEST_PLACES.contains(&name)
                || PLACES.contains(&name);
            if valued {
                let value = match inline {
                    Some(value) => value.to_string(),
                    None => words
                        .next()
                        .ok_or_else(|| format!("rsync --{name} without a value"))?
                        .literal()?
                        .to_string(),
                };
                if DEST_PLACES.contains(&name) {
                    dest_places.push(value);
                } else if PLACES.contains(&name) {
                    places.push(value);
                }
                continue;
            }
            let flag = name.strip_prefix("no-").unwrap_or(name);
            if inline.is_some() || !LONG_FLAGS.contains(&flag) {
                return Err(format!("rsync --{name}"));
            }
            remove_sources |= name == "remove-source-files";
            continue;
        }
        let flags = &text[1..];
        for (at, flag) in flags.char_indices() {
            if "BfT@".contains(flag) {
                let rest = &flags[at + 1..];
                let value = if rest.is_empty() {
                    words
                        .next()
                        .ok_or_else(|| format!("rsync -{flag} without a value"))?
                        .literal()?
                        .to_string()
                } else {
                    rest.to_string()
                };
                if flag == 'T' {
                    dest_places.push(value);
                }
                break;
            }
            if !SHORT_FLAGS.contains(flag) {
                return Err(format!("rsync -{flag}"));
            }
        }
    }
    if operands.iter().any(|operand| rsync_remote(operand)) {
        return Err("rsync with a remote place".into());
    }
    let mut found = places;
    // One operand only lists it.
    if let Some((dest, sources)) = operands.split_last().filter(|_| operands.len() > 1) {
        found.push(dest.clone());
        let base = dest.trim_end_matches('/');
        for place in dest_places {
            if place.starts_with('/') {
                found.push(place);
            } else if base.is_empty() {
                found.push(format!("/{place}"));
            } else {
                // rsync resolves the place from the folder of a file destination, and
                // the words do not say whether the destination is a file. Without `..`
                // both readings stay below the destination's folder.
                if place.split('/').any(|part| part == "..") {
                    return Err("rsync with a place that leaves its destination".into());
                }
                found.push(format!("{base}/{place}"));
            }
        }
        if remove_sources {
            found.extend(sources.iter().cloned());
        }
    }
    Ok(found)
}

/// `dd`: the `of=` operand is written. An operand or option that is not known
/// gives an error.
fn dd(args: &[Word]) -> Result<Vec<String>, String> {
    const KEYS: &[&str] = &[
        "if", "bs", "ibs", "obs", "cbs", "count", "skip", "seek", "iseek", "oseek", "conv",
        "iflag", "oflag", "status",
    ];
    let mut found = Vec::new();
    for word in args {
        let text = word.literal()?;
        match text.split_once('=') {
            Some(("of", path)) => found.push(path.to_string()),
            Some((key, _)) if KEYS.contains(&key) => {}
            _ if matches!(text, "--help" | "--version") => {}
            _ => return Err(format!("dd {text}")),
        }
    }
    Ok(found)
}

/// `cp`, `mv` and `install`: every operand is a path, and so is the value
/// of `-t` and `--target-directory`, which `operands` would take for an option.
fn with_target_directory(args: &[Word], valued: &[&str]) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--" {
            break;
        }
        if valued.contains(&text) {
            words.next();
            continue;
        }
        if let Some(long) = text.strip_prefix("--") {
            let (key, value) = match long.split_once('=') {
                Some((key, value)) => (key, Some(value)),
                None => (long, None),
            };
            // GNU programs read a long option by any unique prefix of its name.
            if spells_long_option(key, &["strip-program"]) && key.len() > "strip".len() {
                return Err("an install with a strip program".into());
            }
            if spells_long_option(key, &["target-directory"])
                && let Some(dir) = value
            {
                found.push(attached(word, dir)?);
            }
        } else if let Some(dir) = text.strip_prefix("-t").filter(|dir| !dir.is_empty()) {
            found.push(attached(word, dir)?);
        }
    }
    found.extend(operands(args, valued)?);
    Ok(found)
}

/// The value inside an option word, if the word is free of expansions.
fn attached(word: &Word, value: &str) -> Result<String, String> {
    word.literal()?;
    Ok(value.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Editor {
    Sed,
    Perl,
}

/// `sed -i` and `perl -i`: the files are the operands after the script.
///
/// Without `-i`, `perl` is unknown, as its script can do anything. `sed`
/// writes to its output and names no target, unless a script has a `w` or `e`
/// command (see [`sed_script_is_plain`]) or comes from a file, which is not
/// read.
fn in_place_editor(args: &[Word], editor: Editor) -> Result<Vec<String>, String> {
    let mut in_place = false;
    let mut script_given = false;
    // The scripts that `sed` was given with `-e`, and whether one is in a file.
    let mut scripts: Vec<&str> = Vec::new();
    let mut script_file = false;
    let mut found = Vec::new();
    let mut words = args.iter();
    let mut options_end = false;
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if options_end || text == "-" || !text.starts_with('-') {
            found.push(word);
        } else if text == "--" {
            options_end = true;
        } else if let Some(long) = text.strip_prefix("--") {
            let (key, has_value) = match long.split_once('=') {
                Some((key, _)) => (key, true),
                None => (long, false),
            };
            // GNU sed reads a long option by any unique prefix of its name.
            let key = if editor == Editor::Sed {
                unique_long_option(key, &SED_LONG_OPTIONS)
                    .ok_or_else(|| format!("sed with the option `--{key}`, which is not read"))?
            } else {
                key
            };
            match key {
                "in-place" => {
                    if long
                        .split_once('=')
                        .is_some_and(|(_, suffix)| suffix.contains(['/', '*']))
                    {
                        return Err("an in-place edit with a backup in another place".into());
                    }
                    in_place = true;
                }
                "expression" | "file" => {
                    script_given = true;
                    if key == "file" {
                        script_file = true;
                    }
                    let value = match long.split_once('=') {
                        Some((_, value)) => Some(value),
                        None => words.next().map(|w| w.text.as_str()),
                    };
                    if key == "expression" {
                        scripts.extend(value);
                    }
                }
                "line-length" if !has_value => {
                    words.next();
                }
                _ => {}
            }
        } else {
            // A cluster of short options, such as `-ni` or `-pi`.
            let cluster = &text[1..];
            for (at, c) in cluster.char_indices() {
                let rest_is_empty = cluster[at + c.len_utf8()..].is_empty();
                match c {
                    'i' => {
                        // The rest of the word is the backup suffix. With `/` it names
                        // another folder, and `*` stands for the file name.
                        if cluster[at + c.len_utf8()..].contains(['/', '*']) {
                            return Err("an in-place edit with a backup in another place".into());
                        }
                        in_place = true;
                        // BSD sed takes the backup suffix as the next word, and an empty
                        // suffix `''` means no backup. GNU sed has no empty script worth
                        // writing, so the empty word is the suffix there too.
                        if editor == Editor::Sed
                            && rest_is_empty
                            && words
                                .clone()
                                .next()
                                .is_some_and(|next| next.text.is_empty())
                        {
                            words.next();
                        }
                        break;
                    }
                    'e' | 'f' if editor == Editor::Sed => {
                        script_given = true;
                        let attached = &cluster[at + c.len_utf8()..];
                        let value = if rest_is_empty {
                            words.next().map(|w| w.text.as_str())
                        } else {
                            Some(attached)
                        };
                        if c == 'f' {
                            script_file = true;
                        } else {
                            scripts.extend(value);
                        }
                        break;
                    }
                    'e' if editor == Editor::Perl => {
                        script_given = true;
                        let attached = &cluster[at + c.len_utf8()..];
                        let value = if rest_is_empty {
                            words.next().map(|w| w.text.as_str())
                        } else {
                            Some(attached)
                        };
                        scripts.extend(value);
                        break;
                    }
                    // Other perl switches can load a module or change how the
                    // script is read.
                    c if editor == Editor::Perl && !matches!(c, 'p' | 'n' | 'l' | 'w') => {
                        return Err(format!("perl with the switch `-{c}`, which is not read"));
                    }
                    'l' if editor == Editor::Sed => {
                        if rest_is_empty {
                            words.next();
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    if editor == Editor::Perl {
        if !in_place {
            return Err("perl without -i".into());
        }
        // A perl script can do anything. Only a plain substitution is read.
        if scripts.is_empty() || !scripts.iter().all(|script| perl_script_is_plain(script)) {
            return Err("perl -i with a script that is not one plain substitution".into());
        }
    } else {
        if script_file {
            return Err("sed with a script file".into());
        }
        if !script_given {
            scripts.extend(found.first().map(|w| w.text.as_str()));
        }
        // The script is checked with `-i` too: `w` and `e` work the same there.
        if !scripts.iter().all(|script| sed_script_is_plain(script)) {
            return Err("sed with a script that may write a file or run a command".into());
        }
        if !in_place {
            return Ok(Vec::new());
        }
    }
    let files = if script_given {
        &found[..]
    } else {
        found.get(1..).unwrap_or(&[])
    };
    files.iter().map(|w| Ok(w.literal()?.to_string())).collect()
}

/// The long options of GNU sed.
const SED_LONG_OPTIONS: [&str; 17] = [
    "debug",
    "expression",
    "file",
    "follow-symlinks",
    "help",
    "in-place",
    "line-length",
    "null-data",
    "posix",
    "quiet",
    "regexp-extended",
    "sandbox",
    "separate",
    "silent",
    "unbuffered",
    "version",
    "zero-terminated",
];

/// The option of `names` that `key` spells: its full name, or the only name that
/// starts with `key`. GNU programs read long options this way.
fn unique_long_option<'a>(key: &str, names: &[&'a str]) -> Option<&'a str> {
    if let Some(exact) = names.iter().find(|name| **name == key) {
        return Some(exact);
    }
    let mut matches = names.iter().filter(|name| name.starts_with(key));
    match (matches.next(), matches.next()) {
        (Some(only), None) if !key.is_empty() => Some(only),
        _ => None,
    }
}

/// Whether `key` can spell one of `names`: it is a name, or a name starts with it.
fn spells_long_option(key: &str, names: &[&str]) -> bool {
    !key.is_empty() && names.iter().any(|name| name.starts_with(key))
}

/// True when a `sed` script holds only commands that print, delete, substitute or
/// branch. Any other command fails: `w`, `W` and the `w` flag write a file, `e` and
/// the `e` flag run a command, and `r` and `R` name a file. So do forms that this
/// reader does not know.
///
/// A command is: addresses, an optional `!`, then one of
/// `p d q Q n N g G h H x D P = l z`, a `{` or `}`, `s` or `y` with its parts,
/// `a`, `i` or `c` with its text, a `:label`, or `b`, `t` or `T` with a label.
fn sed_script_is_plain(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let mut at = 0;
    let blank = |c: char| c == ' ' || c == '\t';
    // Skip one delimited part, such as the pattern of `s/pattern/…`. In a pattern,
    // sed versions differ on a delimiter inside `[…]`. So a bracket expression that
    // holds the delimiter, a backslash or a newline fails: both readings then agree.
    fn part(chars: &[char], at: &mut usize, close: char, pattern: bool) -> bool {
        while let Some(&c) = chars.get(*at) {
            *at += 1;
            match c {
                '\\' => *at += 1,
                '\n' => return false,
                c if c == close => return true,
                '[' if pattern => {
                    if chars.get(*at) == Some(&'^') {
                        *at += 1;
                    }
                    if chars.get(*at) == Some(&']') {
                        *at += 1;
                    }
                    loop {
                        match chars.get(*at) {
                            Some(']') => break,
                            Some('[') if matches!(chars.get(*at + 1), Some(':' | '.' | '=')) => {
                                let kind = chars[*at + 1];
                                *at += 2;
                                while !(chars.get(*at) == Some(&kind)
                                    && chars.get(*at + 1) == Some(&']'))
                                {
                                    if chars.get(*at).is_none_or(|c| *c == '\n') {
                                        return false;
                                    }
                                    *at += 1;
                                }
                                *at += 1;
                            }
                            Some(&c) if c == close || c == '\\' || c == '\n' => return false,
                            None => return false,
                            Some(_) => {}
                        }
                        *at += 1;
                    }
                    *at += 1;
                }
                _ => {}
            }
        }
        false
    }
    fn address(chars: &[char], at: &mut usize) -> bool {
        match chars.get(*at) {
            Some('$') => *at += 1,
            Some('/') => {
                *at += 1;
                if !part(chars, at, '/', true) {
                    return false;
                }
                // `I` and `M` change how the pattern matches.
                while matches!(chars.get(*at), Some('I' | 'M')) {
                    *at += 1;
                }
            }
            Some(c) if c.is_ascii_digit() || *c == '+' || *c == '~' => {
                while chars
                    .get(*at)
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '~' | '+'))
                {
                    *at += 1;
                }
            }
            _ => return false,
        }
        true
    }
    loop {
        while chars
            .get(at)
            .is_some_and(|&c| blank(c) || c == ';' || c == '\n')
        {
            at += 1;
        }
        let Some(&first) = chars.get(at) else {
            return true;
        };
        if first == '$' || first == '/' || first.is_ascii_digit() {
            if !address(&chars, &mut at) {
                return false;
            }
            if chars.get(at) == Some(&',') {
                at += 1;
                if !address(&chars, &mut at) {
                    return false;
                }
            }
        }
        while chars.get(at).is_some_and(|&c| blank(c) || c == '!') {
            at += 1;
        }
        let Some(&command) = chars.get(at) else {
            return false;
        };
        at += 1;
        match command {
            '{' | '}' => continue,
            'p' | 'd' | 'n' | 'N' | 'g' | 'G' | 'h' | 'H' | 'x' | 'D' | 'P' | '=' | 'l' | 'z' => {}
            'q' | 'Q' => {
                while chars
                    .get(at)
                    .is_some_and(|&c| blank(c) || c.is_ascii_digit())
                {
                    at += 1;
                }
            }
            's' | 'y' => {
                let Some(&close) = chars.get(at) else {
                    return false;
                };
                at += 1;
                if close == '\\' || close == '\n' || close.is_ascii_alphanumeric() {
                    return false;
                }
                if !part(&chars, &mut at, close, command == 's')
                    || !part(&chars, &mut at, close, false)
                {
                    return false;
                }
                // The flags of `s`. `w` and `e` are not among them.
                while command == 's'
                    && chars.get(at).is_some_and(|c| {
                        c.is_ascii_digit() || matches!(c, 'g' | 'p' | 'I' | 'i' | 'm' | 'M')
                    })
                {
                    at += 1;
                }
            }
            'a' | 'i' | 'c' => {
                // The text runs to the end of the line.
                while chars.get(at).is_some_and(|&c| c != '\n') {
                    at += 1;
                }
                continue;
            }
            ':' | 'b' | 't' | 'T' => {
                while chars.get(at).is_some_and(|&c| blank(c)) {
                    at += 1;
                }
                while chars
                    .get(at)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                {
                    at += 1;
                }
            }
            _ => return false,
        }
        // A command ends at `;`, a newline, `}` or the end of the script.
        while chars.get(at).is_some_and(|&c| blank(c)) {
            at += 1;
        }
        if !matches!(chars.get(at), None | Some(';' | '\n' | '}')) {
            return false;
        }
    }
}

/// True when a `perl` script is one substitution `s/pattern/text/flags` that runs no
/// code. The delimiter is not a letter, a digit, a bracket or white space. The flags
/// are from `g i m s x`, so `e` cannot run the text. The parts hold no `@`, no
/// backquote, no variable and no `(?{`, which make perl run code inside them.
fn perl_script_is_plain(script: &str) -> bool {
    let script = script.trim().trim_end_matches(';').trim_end();
    let mut chars = script.chars();
    if chars.next() != Some('s') {
        return false;
    }
    let Some(close) = chars.next() else {
        return false;
    };
    if close.is_alphanumeric()
        || close.is_whitespace()
        || matches!(close, '\\' | '{' | '(' | '[' | '<' | '\'' | '#' | '_')
    {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    let mut parts = vec![String::new()];
    let mut at = 0;
    while let Some(&c) = rest.get(at) {
        at += 1;
        if c == '\\' {
            let Some(&next) = rest.get(at) else {
                return false;
            };
            at += 1;
            parts.last_mut().expect("a part").extend([c, next]);
        } else if c == close {
            parts.push(String::new());
        } else {
            parts.last_mut().expect("a part").push(c);
        }
    }
    let [pattern, text, flags] = parts.as_slice() else {
        return false;
    };
    // Perl puts a variable into both parts, and a subscript of one can call code. A
    // `$` passes only as a group such as `$1` or `$&` with no subscript after it, or
    // as the end of the pattern. A `$` after a backslash is judged the same way: an
    // even run of backslashes does not escape it.
    let runs_code = |part: &str| {
        let chars: Vec<char> = part.chars().collect();
        part.contains(['@', '`'])
            || part.contains("(?{")
            || part.contains("(??{")
            || chars.iter().enumerate().any(|(at, c)| {
                if *c != '$' {
                    return false;
                }
                let mut next = at + 1;
                match chars.get(next) {
                    None | Some(')' | '|') => return false,
                    Some('&') => next += 1,
                    Some(digit) if digit.is_ascii_digit() => {
                        while chars.get(next).is_some_and(char::is_ascii_digit) {
                            next += 1;
                        }
                    }
                    Some(_) => return true,
                }
                matches!(chars.get(next), Some('[' | '{' | '-'))
            })
    };
    !runs_code(pattern)
        && !runs_code(text)
        && flags
            .chars()
            .all(|flag| matches!(flag, 'g' | 'i' | 'm' | 's' | 'x'))
}

/// `find` reads, unless it deletes, runs a command, or prints to a file.
fn find(args: &[Word]) -> Result<Vec<String>, String> {
    const WRITING: &[&str] = &[
        "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls",
    ];
    match args.iter().find(|a| WRITING.contains(&a.text.as_str())) {
        Some(action) => Err(format!("find {}", action.text)),
        None => Ok(Vec::new()),
    }
}

/// `sort` reads, unless it has an output file (`-o`) or a program to run.
fn sort(args: &[Word]) -> Result<Vec<String>, String> {
    let writes = args.iter().any(|a| {
        let text = a.text.as_str();
        // GNU sort reads a long option by any unique prefix of its name. These
        // options write a file, run a program or name a file to read.
        text.strip_prefix("--").is_some_and(|long| {
            spells_long_option(
                long.split_once('=').map_or(long, |(key, _)| key),
                &[
                    "output",
                    "compress-program",
                    "temporary-directory",
                    "files0-from",
                    "random-source",
                ],
            )
        }) || (text.starts_with('-') && !text.starts_with("--") && text.contains(['o', 'T']))
    });
    if writes {
        Err("sort with an output file".into())
    } else {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod message_and_list_tests {
    use super::{
        MESSAGE_STARTS, MessageSigning, agent_verb_pipeline, awk_reads, cd_target, leading_cd,
        message_signing, plain_pipelines,
    };

    fn read(text: &str) -> MessageSigning {
        message_signing(text, &mut 0)
    }

    #[test]
    fn a_message_is_read_for_actions_not_names() {
        for text in [
            "The owner approved the plan in adlc-next.",
            "Cert ref: `refs/adlc/T-x/cert`.",
            "See /src/adlc-next/docs. The plan was approved.",
            "The approve verb and update-ref are reserved.",
        ] {
            assert_eq!(read(text), MessageSigning::None, "{text}");
        }
        for text in [
            "Please run adlc-next approve.",
            "Owner: `adlc-next --run T-x approve`",
            "Run adlc-'next' app\"rove\" now",
            "x({cmd:'adlc-next approve'})",
            "git update-ref refs/adlc/T-x/cert HEAD",
            "echo x | tee .git/refs/adlc/cert/T-x",
        ] {
            assert_eq!(read(text), MessageSigning::Action, "{text}");
        }
    }

    #[test]
    fn the_message_scan_has_a_budget_across_strings() {
        let line = "Then git log refs/adlc/x.";
        let mut starts = 0;
        let mut found = MessageSigning::None;
        for _ in 0..=MESSAGE_STARTS {
            found = message_signing(line, &mut starts);
            if found != MessageSigning::None {
                break;
            }
        }
        assert_eq!(found, MessageSigning::TooLong);
        let long = ["adlc-next approved refs/adlc/x"; 200].join(" ");
        assert_eq!(read(&long), MessageSigning::TooLong);
    }

    #[test]
    fn awk_reads_only_a_proven_program() {
        for args in [
            &["{print $1}", "a.txt"][..],
            &["-F", ":", "NR>1 {print $1}", "a.txt", "-"],
            &[
                "-F:",
                "-v",
                "n=2",
                "-vm=3",
                "--",
                "$2 > n {c++} END {print c}",
            ],
            &["/x/ || /y/ {print}", "a.txt"],
            &["NR==1", "a.txt", "FS=,"],
        ] {
            assert!(awk_reads(args), "{args:?}");
        }
        for args in [
            &[][..],
            &["", "a.txt"],
            &["-f", "x.awk", "a.txt"],
            &["-i", "inplace", "{print}", "a.txt"],
            &["-l", "lib", "{print}"],
            &["-o", "{print}"],
            &["-v", "1n=2", "{print}"],
            &["-v", "{print}"],
            &["-F"],
            &["{print}", "-i", "a.txt"],
            &["BEGIN { system(\"ls\") }"],
            &["BEGIN { \"ls\" | getline x }"],
            &["BEGIN { getline l < \"a.txt\" }"],
            &["{ print > \"out.txt\" }", "a.txt"],
            &["{ print >> \"out.txt\" }", "a.txt"],
            &["{ if ($1 > 2) print }", "a.txt"],
            &["{ print | \"sh\" }", "a.txt"],
            &["{ print |& \"sh\" }", "a.txt"],
            &["/a|b/", "a.txt"],
            &["@load \"x\"; {print}"],
            &["@include \"x.awk\""],
            &["BEGIN { extension(\"x.so\", \"f\") }"],
            &["/\"/ { print } /\"/; BEGIN { system(\"ls\") }"],
        ] {
            assert!(!awk_reads(args), "{args:?}");
        }
    }

    #[test]
    fn leading_cd_splits_only_a_plain_folder_and_and() {
        assert_eq!(
            leading_cd("cd /repo && for f in a; do cat $f; done"),
            Some(("/repo".into(), "for f in a; do cat $f; done"))
        );
        assert_eq!(
            leading_cd("  cd\t/repo&&ls $x"),
            Some(("/repo".into(), "ls $x"))
        );
        for command in [
            "cd /repo; ls $x",
            "cd /repo || ls $x",
            "cd /repo &&",
            "cd '/repo' && ls $x",
            "cd $HOME && ls $x",
            "cd ~/repo && ls $x",
            "cd repo && ls $x",
            "cd -P /repo && ls $x",
            "cd /repo x && ls $x",
            "cdx /repo && ls $x",
        ] {
            assert_eq!(leading_cd(command), None, "{command}");
        }
    }

    #[test]
    fn agent_verb_pipelines_are_literal_and_read_no_file() {
        for (command, verb) in [
            ("adlc-next done", "done"),
            ("adlc-next done | head", "done"),
            ("adlc-next --run T-1 status | tail -n 5", "status"),
            ("adlc-next next | head -20 | tail --lines=+3", "next"),
            ("adlc-next next | jq .step", "next"),
            ("adlc-next status | jq -r '.step'", "status"),
            ("adlc-next next | jq --arg a b -c '.x' | head -5", "next"),
            ("adlc-next why | grep -i owner", "why"),
            ("adlc-next why | grep -in -e owner -e step", "why"),
            ("adlc-next why | grep -C 2 owner", "why"),
            ("adlc-next done 2>&1", "done"),
            ("adlc-next done 2>&1 | head -80", "done"),
            ("adlc-next next 2>&1 >&2 | jq .step", "next"),
        ] {
            assert_eq!(agent_verb_pipeline(command), Some(verb), "{command}");
        }
        for command in [
            "adlc-next --session s done",
            "adlc-next done --session=s",
            "adlc-next approve",
            "adlc-next done | head x.txt",
            "adlc-next done | sort",
            "adlc-next done > x",
            "adlc-next done 2> x",
            "adlc-next done 2>&1 > x",
            "adlc-next done >&x",
            "adlc-next done 2>&\"1\"",
            "adlc-next done 2>&1-",
            "adlc-next done {fd}>&1",
            "adlc-next done 2>&1 &> x",
            "adlc-next done < x",
            "adlc-next done | head -80 2>&1",
            "adlc-next done &",
            "adlc-next done && true",
            "adlc-next answer \"$X\"",
            "adlc-next answer *",
            "A=1 adlc-next done",
            "date | adlc-next done",
            "adlc-next done | head -n x",
            "adlc-next next | jq",
            "adlc-next next | jq . x.json",
            "adlc-next next | jq -i .x",
            "adlc-next next | jq --in-place .x",
            "adlc-next next | jq --rawfile a x .x",
            "adlc-next next | jq -L lib .x",
            "adlc-next next | jq . > x.json",
            "adlc-next next | jq \"$F\"",
            "adlc-next next | jq -r .x | sh",
            "adlc-next next | grep",
            "adlc-next next | grep x y",
            "adlc-next next | grep -r x",
            "adlc-next next | grep -R x",
            "adlc-next next | grep -f p",
            "adlc-next next | grep --include=x x",
            "adlc-next next | grep -e x y",
            "adlc-next next | grep -A3 x",
            "adlc-next next | grep -m x y",
        ] {
            assert_eq!(agent_verb_pipeline(command), None, "{command}");
        }
    }

    #[test]
    fn cargo_fmt_check_is_the_check_form_alone() {
        for command in [
            "cargo fmt --check",
            "cargo fmt --all --check",
            "cargo fmt -- --check",
            "cargo +nightly fmt --all -- --check",
            "cargo fmt -p example --check",
            "cargo fmt --package=example --check -q",
        ] {
            assert!(crate::shell::cargo_fmt_check(command), "{command}");
        }
        for command in [
            "cargo fmt",
            "cargo fmt --all",
            "cargo fmt --check -- --emit files",
            "cargo fmt -- --check --emit files",
            "cargo fmt --check --manifest-path x/Cargo.toml",
            "cargo --config alias.fmt=run fmt --check",
            "cargo + fmt --check",
            "cargo fmt -p --check",
            "cargo fmt --check && ls",
            "ls | cargo fmt --check",
            "A=1 cargo fmt --check",
            "cargo fmt --check $X",
            "cargo fmt --check `x`",
            "cargo fmt --check &",
            "cargo clippy",
            "cargo fmt -- --check --config-path x",
        ] {
            assert!(!crate::shell::cargo_fmt_check(command), "{command}");
        }
    }

    #[test]
    fn a_cd_target_is_one_literal_absolute_folder() {
        assert_eq!(cd_target("cd /repo").as_deref(), Some("/repo"));
        assert_eq!(cd_target("cd 'C:\\repo'"), None);
        for part in [
            "cd",
            "cd .",
            "cd -P /repo",
            "cd /repo /x",
            "cd $HOME",
            "cd ~",
            "cd /re*",
            "cd /repo > x",
        ] {
            assert_eq!(cd_target(part), None, "{part}");
        }
    }

    #[test]
    fn plain_pipelines_keep_single_quoted_text_as_data() {
        let pipelines = plain_pipelines("grep -n 'a\\|b' x | head; ls 2>&1").unwrap();
        assert_eq!(pipelines.len(), 2);
        assert_eq!(pipelines[0][0].0, ["grep", "-n", "a\\|b", "x"]);
        assert_eq!(pipelines[0][1].0, ["head"]);
        assert!(pipelines[1][0].1, "the redirect is reported");
        for command in [
            "grep \"$X\" y",
            "grep x y &",
            "a=1 grep x",
            "grep x # y",
            "cat <<E\nx\nE",
        ] {
            assert!(plain_pipelines(command).is_none(), "{command}");
        }
    }
}

#[cfg(test)]
mod agent_verb_tests {
    use super::{AgentCommand, agent_command, agent_verb_pipeline, single_quoted_words};

    /// Each row: a command, the verb that [`agent_command`] reads (the Claude Code adapter's
    /// plain form), and the verb that [`agent_verb_pipeline`] reads (the command-list form).
    /// The rows hold every form that either reader refuses, and near misses that one or both
    /// accept.
    const VECTORS: &[(&str, Option<&str>, Option<&str>)] = &[
        // Accepted by both.
        ("adlc-next next", Some("next"), Some("next")),
        ("  adlc-next\tnext  ", Some("next"), Some("next")),
        (
            "adlc-next --run T-1 status --json",
            Some("status"),
            Some("status"),
        ),
        (
            "adlc-next --run T-1 --run T-2 done",
            Some("done"),
            Some("done"),
        ),
        ("adlc-next start 'a b'", Some("start"), Some("start")),
        ("adlc-next start 'x=y'", Some("start"), Some("start")),
        ("adlc-next done ''", Some("done"), Some("done")),
        ("'adlc-next' next", Some("next"), Some("next")),
        (
            "adlc-next answer D1 a_./:,@%+=-b",
            Some("answer"),
            Some("answer"),
        ),
        // Accepted by the plain form only.
        ("adlc-next --session s-1 done", Some("done"), None),
        ("adlc-next --run T-1 --session s-1 done", Some("done"), None),
        ("adlc-next done --session s-1", Some("done"), None),
        ("adlc-next start x=y", Some("start"), None),
        (
            "adlc-next start 'Fix it; then $HOME & `x` > y'",
            Some("start"),
            None,
        ),
        ("adlc-next start 'a\rb'", Some("start"), None),
        ("adlc-next start 'a\\b'", Some("start"), None),
        ("adlc-next start 'two\nlines'", Some("start"), Some("start")),
        // Accepted by the command-list form only.
        ("adlc-next done | head", None, Some("done")),
        ("adlc-next done | head -n 5 | tail -1", None, Some("done")),
        ("adlc-next next | jq .step", None, Some("next")),
        ("adlc-next done 2>&1", None, Some("done")),
        ("adlc-next done 2>&1 | head -80", None, Some("done")),
        ("adlc-next done |& head", None, Some("done")),
        ("adlc-next done;", None, Some("done")),
        ("adlc-next done\n", None, Some("done")),
        ("adlc-next done # note", None, Some("done")),
        ("adlc-next start \"text\"", None, Some("start")),
        ("adlc-next \"next\"", None, Some("next")),
        ("adlc-next start a#b", None, Some("start")),
        ("adlc-next start a~b", None, Some("start")),
        ("adlc-next start a]b", None, Some("start")),
        ("adlc-next start a!b", None, Some("start")),
        ("adlc-next start a^b", None, Some("start")),
        ("adlc-next start \u{e9}", None, Some("start")),
        ("adlc-next start a\u{b}b", None, Some("start")),
        // Refused by both.
        ("", None, None),
        ("adlc-next", None, None),
        ("adlc-next stop", None, None),
        ("adlc-next approve", None, None),
        ("adlc-next approve | head", None, None),
        ("adlc-next update | head", None, None),
        ("adlc-next Next", None, None),
        ("adlc-next nexts", None, None),
        ("adlc-next --verbose next", None, None),
        ("adlc-next --run T-1", None, None),
        ("adlc-next --run", None, None),
        ("adlc-next --session=s-1 done", None, None),
        ("adlc-next --session s-1 done | head", None, None),
        ("adlc-next done --session=s-1 | head", None, None),
        ("adlc-next $V done", None, None),
        ("adlc-next done $X", None, None),
        ("adlc-next answer D1 \"$TEXT\"", None, None),
        ("adlc-next $'next'", None, None),
        ("adlc-next done ${X}", None, None),
        ("adlc-next done *", None, None),
        ("adlc-next done a?", None, None),
        ("adlc-next done {a,b}", None, None),
        ("adlc-next done [ab]", None, None),
        ("adlc-next done ~/x", None, None),
        ("adlc-next done a\\ b", None, None),
        ("adlc-next answer D1 it\\'s", None, None),
        ("adlc-next \\\ndone", None, None),
        ("adlc-next done \\", None, None),
        ("adlc-next done a\rb", None, None),
        ("adlc-next done\0", None, None),
        ("adlc-next done $(cat x)", None, None),
        ("adlc-next done `cat x`", None, None),
        ("adlc-next done (x)", None, None),
        ("adlc-next done 'open", None, None),
        ("adlc-next done \"open", None, None),
        ("adlc-next done > out.txt", None, None),
        ("adlc-next done >> out.txt", None, None),
        ("adlc-next done &> out.txt", None, None),
        ("adlc-next done 2>err.txt", None, None),
        ("adlc-next done >&out.txt", None, None),
        ("adlc-next done < in.txt", None, None),
        ("adlc-next done <<< x", None, None),
        ("adlc-next done << EOF", None, None),
        ("adlc-next done | head 2>&1", None, None),
        ("adlc-next done | head > x", None, None),
        ("adlc-next done | head /etc/passwd", None, None),
        ("adlc-next done | tee x", None, None),
        ("adlc-next done | sort", None, None),
        ("adlc-next done && touch x", None, None),
        ("adlc-next done || touch x", None, None),
        ("adlc-next done; rm -rf src", None, None),
        ("adlc-next done\ntouch x", None, None),
        ("adlc-next done &", None, None),
        ("adlc-next done & head", None, None),
        ("date && adlc-next done", None, None),
        ("ADLC_NEXT_EVAL=x adlc-next next", None, None),
        ("adlc-next done x=y | head", None, None),
        ("env adlc-next next", None, None),
        ("./adlc-next next", None, None),
        ("/usr/local/bin/adlc-next next", None, None),
        ("adlc-next.exe next", None, None),
        ("# adlc-next next", None, None),
    ];

    #[test]
    fn both_agent_verb_readers_refuse_the_same_vectors() {
        for &(command, plain, listed) in VECTORS {
            assert_eq!(
                agent_command(command).map(|found| found.verb),
                plain,
                "agent_command {command:?}"
            );
            assert_eq!(
                agent_verb_pipeline(command),
                listed,
                "agent_verb_pipeline {command:?}"
            );
        }
    }

    #[test]
    fn the_plain_form_keeps_each_session_before_the_verb() {
        for (command, sessions) in [
            ("adlc-next next", &[][..]),
            ("adlc-next --session a next", &["a"][..]),
            (
                "adlc-next --run T-1 --session a --session b next",
                &["a", "b"],
            ),
            ("adlc-next --session 'a b' next", &["a b"]),
            ("adlc-next next --session a", &[]),
        ] {
            assert_eq!(
                agent_command(command),
                Some(AgentCommand {
                    verb: "next",
                    sessions: sessions.iter().map(|s| s.to_string()).collect(),
                }),
                "{command:?}"
            );
        }
    }

    #[test]
    fn single_quoted_words_read_only_plain_and_single_quoted_text() {
        assert_eq!(
            single_quoted_words("a 'b c'd '' e"),
            Some(vec!["a".into(), "b cd".into(), "".into(), "e".into()])
        );
        assert_eq!(single_quoted_words(""), Some(vec![]));
        for command in [
            "a \"b\"", "a $b", "a\\ b", "a # b", "a \\\nb", "a;", "a\nb", "a | b", "a > b", "a~",
            "a*", "a{", "a}", "a[", "a]", "a?", "a!", "a^", "a&", "a<b", "(a)", "`a`", "a\rb",
            "a\u{b}", "\u{e9}", "'open",
        ] {
            assert_eq!(single_quoted_words(command), None, "{command:?}");
        }
    }
}

#[cfg(test)]
mod disk_place_tests {
    use super::*;

    /// A chained `cd` joins the folders with `/`. The disk check must still find a folder
    /// below a `\\?\` working folder.
    #[cfg(windows)]
    #[test]
    fn a_verbatim_folder_joined_with_slashes_is_found_on_disk() {
        let scratch = adlc_conformance::fixture::Scratch::under(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            "disk-place-verbatim",
        );
        let base = scratch.path.canonicalize().unwrap();
        std::fs::create_dir_all(base.join("repo").join("src").join("vendor")).unwrap();
        let text = base.to_str().unwrap();
        assert!(text.starts_with(r"\\?\"), "{text}");
        let joined = std::path::Path::new(&format!("{text}/repo/src")).join("vendor");
        assert!(disk_place(&joined).is_dir(), "{}", joined.display());
        assert!(!disk_place(&base.join("repo/src/missing")).is_dir());
    }

    #[cfg(not(windows))]
    #[test]
    fn other_platforms_keep_the_joined_path() {
        for path in [r"\\?\C:\work/src", "/work/repo/src", "src/vendor"] {
            assert_eq!(
                disk_place(std::path::Path::new(path)),
                std::path::Path::new(path)
            );
        }
    }

    /// The chained `cd` of a nested repository reaches the same rule as on Linux.
    #[test]
    fn a_chained_cd_below_the_working_folder_reads_the_existing_folder() {
        let scratch = adlc_conformance::fixture::Scratch::under(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            "disk-place-chained-cd",
        );
        let root = scratch.path.canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(root.join("src").join("vendor")).unwrap();
        let root = root.to_str().unwrap();
        let line = read_checked("cd src && cd vendor && touch a", Some(root), Some(root))
            .unwrap_or_else(|error| panic!("{error:?}"));
        assert!(!line.commands.is_empty());
    }
}
