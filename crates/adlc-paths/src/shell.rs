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

use crate::tools::Target;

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

/// The agent verbs: the `adlc-next` commands that the agent runs for itself (contract 8,
/// "The Claude Code adapter").
pub const AGENT_VERBS: &[&str] = &["start", "next", "done", "answer", "status", "why", "rebase"];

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
    if words.first() != Some(&"adlc-next")
        || words
            .iter()
            .any(|word| *word == "--session" || word.starts_with("--session="))
    {
        return None;
    }
    let mut rest = &words[1..];
    while let ["--run", _, more @ ..] = rest {
        rest = more;
    }
    let verb = AGENT_VERBS
        .iter()
        .copied()
        .find(|verb| rest.first() == Some(verb))?;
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
const MESSAGE_RESERVED_VERBS: &[&str] = &["grant", "confirm", "reopen", "archive"];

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

struct SigningFacts {
    names: Names,
    markers: bool,
    writes: std::collections::BTreeSet<String>,
    values: ProgramValues,
}

type ProgramValues = std::collections::BTreeMap<String, Option<Vec<String>>>;

fn add_program_values(values: &mut ProgramValues, name: String, more: Option<Vec<String>>) {
    match values.entry(name) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(more);
        }
        std::collections::btree_map::Entry::Occupied(mut entry) => match (entry.get_mut(), more) {
            (Some(known), Some(more)) => {
                known.extend(more);
                known.sort();
                known.dedup();
            }
            (known, _) => *known = None,
        },
    }
}

/// Keep all literal values visible on this line, not a guess about execution
/// order. Any unreadable assignment makes that name unknown for substitution.
fn literal_program_values(commands: &[Command]) -> ProgramValues {
    let mut values = ProgramValues::new();
    for cmd in commands {
        let Names::Some(names) = assigned_names(std::slice::from_ref(cmd)) else {
            return ProgramValues::new();
        };
        let mut words = skip_assignments(&cmd.words);
        loop {
            let prefix = signing_prefix_len(words);
            if prefix == 0 {
                break;
            }
            words = skip_assignments(&words[prefix..]);
        }
        for name in names {
            let assigned: Vec<_> = cmd
                .words
                .iter()
                .filter(|word| {
                    word.text
                        .split_once('=')
                        .is_some_and(|(key, _)| key == name)
                })
                .collect();
            let program = words.first().and_then(program_key);
            let known = if program.as_deref().is_some_and(|name| {
                ["read", "mapfile", "readarray", "getopts", "printf"].contains(&name)
            }) {
                None
            } else if program.as_deref() == Some("set")
                && words.get(1).is_some_and(|word| word.text == "--")
            {
                let operands = words[2..]
                    .iter()
                    .map(|word| word.literal().ok().map(str::to_string))
                    .collect::<Option<Vec<_>>>();
                operands.and_then(|values| {
                    if ["@", "*"].contains(&name.as_str()) {
                        Some(vec![values.join(" ")])
                    } else {
                        name.parse::<usize>()
                            .ok()
                            .and_then(|position| position.checked_sub(1))
                            .and_then(|position| values.get(position).cloned())
                            .map(|value| vec![value])
                    }
                })
            } else if words
                .first()
                .is_some_and(|word| word.plain && word.text == "for")
                && words.get(1).is_some_and(|word| word.text == name)
                && words.get(2).is_some_and(|word| word.text == "in")
            {
                words[3..]
                    .iter()
                    .map(|word| word.literal().ok().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
            } else if !assigned.is_empty() {
                assigned
                    .iter()
                    .map(|word| {
                        word.literal()
                            .ok()?
                            .split_once('=')
                            .map(|(_, value)| value.to_string())
                    })
                    .collect::<Option<Vec<_>>>()
            } else {
                None
            };
            add_program_values(&mut values, name, known);
        }
    }
    values
}

fn simple_variable(word: &Word) -> Option<&str> {
    if !word.dollar {
        return None;
    }
    let name = word.text.strip_prefix('$')?;
    let name = if name.starts_with('{') {
        name.strip_prefix('{')?.strip_suffix('}')?
    } else {
        name
    };
    (assignment_name(name)
        || ["@", "*"].contains(&name)
        || !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()))
    .then_some(name)
}

fn signing_file(text: &str) -> String {
    let prefix = if text.starts_with('/') { "/" } else { "" };
    let parts = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    format!("{prefix}{}", parts.join("/"))
}

fn signing_writes(commands: &[Command]) -> std::collections::BTreeSet<String> {
    let mut writes = std::collections::BTreeSet::new();
    for cmd in commands {
        for (kind, word) in &cmd.redirects {
            let file_redirect = *kind == Redirect::Write
                || *kind == Redirect::Duplicate
                    && word.text != "-"
                    && !word.text.bytes().all(|byte| byte.is_ascii_digit());
            if file_redirect && let Ok(file) = word.literal() {
                writes.insert(signing_file(file));
            }
        }
        let words = skip_assignments(&cmd.words);
        if words.first().and_then(program_key).as_deref() == Some("tee") {
            for word in words[1..].iter().filter(|word| !word.text.starts_with('-')) {
                if let Ok(file) = word.literal() {
                    writes.insert(signing_file(file));
                }
            }
        }
    }
    writes
}

/// A runner that reads its code from a literal script file, not from stdin.
/// Its stdin, such as a heredoc, is then data for the script. Interactive
/// options make a runner read more code from stdin after the script.
fn script_file_runner(name: &str, kind: CodeRunner, args: &[Word]) -> bool {
    if kind == CodeRunner::Cmd || stdin_code(name, kind, args) {
        return false;
    }
    let Some(script) = script_operand(name, Some(kind), args) else {
        return false;
    };
    if [
        "-",
        "/dev/stdin",
        "/dev/fd/0",
        "/proc/self/fd/0",
        PROCESS_PATH,
    ]
    .contains(&script)
    {
        return false;
    }
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        if text == "--" || !text.starts_with(['-', '+']) {
            break;
        }
        let short = text.starts_with('-') && !text.starts_with("--");
        if text == "--interactive"
            || short && text.contains('i')
            || kind == CodeRunner::Php && short && text.contains('a')
        {
            return false;
        }
        i += runner_option_span(name, kind, text);
    }
    true
}

fn script_operand<'a>(name: &str, kind: Option<CodeRunner>, args: &'a [Word]) -> Option<&'a str> {
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.literal().ok()?;
        if text == "--" {
            return args.get(i + 1)?.literal().ok();
        }
        if !(text.starts_with('-') || kind == Some(CodeRunner::Shell) && text.starts_with('+'))
            || text == "-"
        {
            return Some(text);
        }
        if kind == Some(CodeRunner::Python) && text == "-m" {
            return None;
        }
        if matches!(kind, Some(CodeRunner::Awk | CodeRunner::Php)) {
            if text == "-f" || text == "--file" {
                return args.get(i + 1)?.literal().ok();
            }
            if let Some(file) = text
                .strip_prefix("-f")
                .or_else(|| text.strip_prefix("--file="))
            {
                return Some(file);
            }
        }
        i += kind.map_or(1, |kind| runner_option_span(name, kind, text));
    }
    None
}

impl SigningFacts {
    fn runs_written_script(
        &self,
        name: &str,
        kind: Option<CodeRunner>,
        args: &[Word],
        redirects: &[(Redirect, Word)],
    ) -> bool {
        self.markers
            && (script_operand(name, kind, args)
                .is_some_and(|file| self.writes.contains(&signing_file(file)))
                || redirects.iter().any(|(redirect, word)| {
                    *redirect == Redirect::Read
                        && word
                            .literal()
                            .is_ok_and(|file| self.writes.contains(&signing_file(file)))
                }))
    }
}

fn signing_prefix_len(words: &[Word]) -> usize {
    match words.first().and_then(program_key).as_deref() {
        Some("builtin") => return 1,
        Some("time") => return time_prefix_len(words),
        _ => {}
    }
    if words
        .first()
        .is_some_and(|word| word.plain && matches!(word.text.as_str(), "{" | "}"))
    {
        return 1;
    }
    match words
        .first()
        .filter(|word| word.plain)
        .and_then(program_key)
        .as_deref()
    {
        Some("time") => time_prefix_len(words),
        Some("coproc") => {
            if words
                .get(2)
                .is_some_and(|word| word.plain && word.text == "{")
            {
                3
            } else {
                1
            }
        }
        Some(
            "if" | "then" | "elif" | "else" | "do" | "while" | "until" | "!" | "{" | "}"
            | "builtin" | "noglob" | "nocorrect" | "-",
        ) => 1,
        // `function NAME` starts a definition; its body follows as commands.
        Some("function") => words.len().min(2),
        _ => 0,
    }
}

/// The words of `time` and its options before the timed program. External
/// `time` takes `-o`/`--output` and `-f`/`--format` values; every other word
/// that starts with `-` is read as an option.
fn time_prefix_len(words: &[Word]) -> usize {
    let mut i = 1;
    while let Some(word) = words.get(i) {
        let text = word.text.as_str();
        if !text.starts_with('-') || text == "-" {
            break;
        }
        i += 1;
        if text == "--" {
            break;
        }
        if matches!(text, "--output" | "--format") {
            i += 1;
        } else if !text.starts_with("--")
            && let Some(at) = text.find(['o', 'f'])
            && at + 1 == text.len()
        {
            i += 1;
        }
    }
    i.min(words.len())
}

#[derive(Default)]
struct SigningRead {
    stop: bool,
    grant: bool,
    archive: bool,
    reopen: bool,
    remote_answer: bool,
    update: bool,
    completion: bool,
    mcp: bool,
    /// `adlc-next serve`, the request interface of harness plugins.
    serve: bool,
    hook: bool,
    /// A script or a renamed program is given a Claude Code hook event, as the adapter's hook is.
    hook_copy: bool,
    /// The program name is not literal, and an argument names a reserved `adlc-next` verb.
    unread_program: bool,
    /// The text is a shell command, not message or page text. Only then do the rules for an
    /// unread program name and for hook copies apply.
    shell: bool,
    variable_verb: bool,
    /// The `adlc-next` verb, or a global option value before it, is not literal.
    unknown_verb: bool,
    parse_error: bool,
    hidden_code: bool,
    too_deep: bool,
    program_config: bool,
}

pub(crate) fn signing_denial(command: &str) -> Option<SigningDenial> {
    signing_denial_as(command, true)
}

/// `shell` is false for message and page text, which the signing scan reads as if it were shell.
fn signing_denial_as(command: &str, shell: bool) -> Option<SigningDenial> {
    if names_eval_variable(command) {
        return Some(SigningDenial::Eval);
    }
    if names_grant_variable(command) {
        return Some(SigningDenial::Grant);
    }
    if names_launch_path_variable(command) {
        return Some(SigningDenial::LaunchPath);
    }
    let (reserved, state) = signing_read(command, shell);
    reserved.then(|| {
        if state.too_deep {
            SigningDenial::TooDeep
        } else if state.unread_program {
            SigningDenial::UnreadProgram
        } else if state.hook_copy {
            SigningDenial::HookCopy
        } else if state.variable_verb && !state.update {
            SigningDenial::VariableVerb
        } else if state.stop {
            SigningDenial::Stop
        } else if state.grant {
            SigningDenial::GrantVerb
        } else if state.archive {
            SigningDenial::ArchiveVerb
        } else if state.reopen {
            SigningDenial::ReopenVerb
        } else if state.remote_answer {
            SigningDenial::RemoteAnswerVerb
        } else if state.update {
            SigningDenial::Update
        } else if state.completion {
            SigningDenial::Completion
        } else if state.mcp {
            SigningDenial::McpServer
        } else if state.serve {
            SigningDenial::ServeVerb
        } else if state.hook {
            SigningDenial::HookCommand
        } else if state.parse_error {
            SigningDenial::ParseError
        } else if state.hidden_code {
            SigningDenial::HiddenCode
        } else if state.program_config {
            SigningDenial::ProgramConfig
        } else if tokenise(command)
            .and_then(split_commands)
            .is_ok_and(|commands| git_environment_redirect(&commands))
        {
            // Preserve the established next action for top-level git environment
            // redirection. Nested config still gets the signing refusal.
            SigningDenial::GitEnvironment
        } else {
            SigningDenial::Command
        }
    })
}

/// Reads a command for reserved actions: whether it is reserved, and what the reading found.
fn signing_read(command: &str, shell: bool) -> (bool, SigningRead) {
    fn reserved(
        command: &str,
        depth: usize,
        state: &mut SigningRead,
        inherited: Option<&SigningFacts>,
        inherited_pipe: bool,
    ) -> bool {
        state.stop |= stop_markers(command);
        if depth > 8 {
            state.too_deep = true;
            return true;
        }
        // The ordinary view hides substitutions. Their text can still run the hook or a
        // reserved verb under an unread name, as in `echo $($X hook post-tool-use)`.
        if state.shell
            && substitution_texts(command).is_some_and(|texts| {
                texts
                    .iter()
                    .any(|text| unread_shell_code(text, depth, state, inherited, inherited_pipe))
            })
        {
            return true;
        }
        let commands = match tokenise(command).and_then(split_commands) {
            Ok(commands) => commands,
            Err(_)
                if signing_markers(command)
                    || dashboard_markers(command)
                    || update_markers(command) =>
            {
                // Notes in a here-document body are data for `cat` or `tee`. Every other
                // unreadable line with reserved text stays a parse error.
                match heredoc_data_commands(command).filter(|_| state.shell && depth == 0) {
                    Some(commands) => commands,
                    None => {
                        state.parse_error = true;
                        return true;
                    }
                }
            }
            Err(_) => match unreadable_code(command) {
                Some(commands) => commands,
                None => return false,
            },
        };
        let mut facts = SigningFacts {
            names: assigned_names(&commands),
            markers: signing_markers(command)
                || dashboard_markers(command)
                || update_markers(command)
                || state.shell
                    && (hook_markers(command) || mcp_markers(command) || serve_markers(command)),
            writes: signing_writes(&commands),
            values: literal_program_values(&commands),
        };
        if let Some(inherited) = inherited {
            facts.names.inherit(&inherited.names);
            facts.markers |= inherited.markers;
            facts.writes.extend(inherited.writes.iter().cloned());
            for (name, values) in &inherited.values {
                add_program_values(&mut facts.values, name.clone(), values.clone());
            }
        }
        let mut groups = Vec::new();
        commands.iter().any(|cmd| {
            let mut piped = inherited_pipe
                || cmd.before == Some(Sep::Pipe)
                || groups.iter().any(|(_, pipe)| *pipe);
            let mut words = cmd.words.as_slice();
            loop {
                words = skip_assignments(words);
                let Some(first) = words.first() else { break };
                let syntax = first.plain.then_some(first.text.as_str());
                let closing = match syntax {
                    Some(GROUP_START | PIPE_GROUP) => Some(GROUP_END),
                    Some("{") => Some("}"),
                    Some("if") => Some("fi"),
                    Some("while" | "until" | "for") => Some("done"),
                    Some("case") => Some("esac"),
                    _ => None,
                };
                if let Some(closing) = closing {
                    piped |= syntax == Some(PIPE_GROUP);
                    groups.push((closing, piped));
                    words = &words[1..];
                } else if matches!(syntax, Some(GROUP_END | "}" | "fi" | "done" | "esac")) {
                    // A ')' in a case pattern is not a subshell closer. Never
                    // let an unmatched closer discard an enclosing pipe scope.
                    if groups
                        .last()
                        .is_some_and(|(closing, _)| Some(*closing) == syntax)
                    {
                        groups.pop();
                    }
                    words = &words[1..];
                } else {
                    let prefix = signing_prefix_len(words);
                    if prefix == 0 {
                        break;
                    }
                    words = &words[prefix..];
                }
                if groups.len() > 8 {
                    state.too_deep = true;
                    return true;
                }
            }
            program(words, depth, state, &facts, piped, &cmd.redirects)
        })
    }
    /// Shell code that the outer shell expands first, such as `sh -c "$X hook post-tool-use"`.
    /// The guard reads its text as written for an unread program name or a hook call only.
    fn unread_shell_code(
        text: &str,
        depth: usize,
        state: &mut SigningRead,
        facts: Option<&SigningFacts>,
        piped: bool,
    ) -> bool {
        if !state.shell {
            return false;
        }
        let mut inner = SigningRead {
            shell: true,
            ..SigningRead::default()
        };
        if !reserved(text, depth + 1, &mut inner, facts, piped) {
            return false;
        }
        state.too_deep |= inner.too_deep;
        state.unread_program |= inner.unread_program;
        state.hook_copy |= inner.hook_copy;
        state.hook |= inner.hook;
        state.mcp |= inner.mcp;
        state.serve |= inner.serve;
        inner.too_deep
            || inner.unread_program
            || inner.hook_copy
            || inner.hook
            || inner.mcp
            || inner.serve
    }
    fn program(
        mut words: &[Word],
        depth: usize,
        state: &mut SigningRead,
        facts: &SigningFacts,
        piped: bool,
        redirects: &[(Redirect, Word)],
    ) -> bool {
        if depth > 8 {
            state.too_deep = true;
            return true;
        }
        // Control words are shell syntax, not the executable. Keep quoted
        // words literal, and allow assignments before or after a prefix.
        loop {
            let before = words.len();
            words = skip_assignments(words);
            let prefix = signing_prefix_len(words);
            words = &words[prefix..];
            if words.len() == before {
                break;
            }
        }
        let Some(first) = words.first() else {
            return false;
        };
        let args = &words[1..];
        let Some(name) = program_key(first) else {
            if facts.markers {
                state.hidden_code = true;
                return true;
            }
            if !matches!(facts.names, Names::All)
                && let Some(Some(values)) =
                    simple_variable(first).and_then(|name| facts.values.get(name))
                && values.len() <= 64
            {
                for value in values {
                    let mut expanded: Vec<_> = value
                        .split_whitespace()
                        .map(|text| Word {
                            text: text.into(),
                            glob: text.contains(['*', '?', '[', '{', '}']),
                            ..Word::new()
                        })
                        .collect();
                    expanded.extend_from_slice(args);
                    if program(&expanded, depth + 1, state, facts, piped, redirects) {
                        state.hidden_code = true;
                        return true;
                    }
                }
                return false;
            }
            // The name may expand to adlc-next, to several words, or to a copy of it. So a
            // reserved verb or a hook event in any argument may reach the core (contract §8).
            if state.shell && names_reserved_verb(args) {
                state.unread_program = true;
                return true;
            }
            // The contents of a substitution used to build a program remain
            // opaque. Do not reinterpret its result as literal shell words.
            if first.text.contains(HIDDEN_WORD) && !piped {
                state.hidden_code |= facts.markers;
                return facts.markers;
            }
            let signal = args.iter().any(|word| {
                word.text.eq_ignore_ascii_case("approve")
                    || simple_variable(word)
                        .and_then(|name| facts.values.get(name))
                        .and_then(Option::as_ref)
                        .is_some_and(|values| {
                            values.iter().any(|value| {
                                value.eq_ignore_ascii_case("approve") || signing_markers(value)
                            })
                        })
            }) || args.first().is_some_and(|word| word.literal().is_ok())
                && (signing_git(args) || program_config(args, state));
            let hidden = piped || facts.markers || signal;
            state.hidden_code |= hidden;
            return hidden;
        };
        if state.shell && name != "adlc-next" && hook_event_call(&name, args) {
            state.hook_copy = true;
            return true;
        }
        if name == "eval" {
            let args = if args.first().is_some_and(|word| word.text == "--") {
                &args[1..]
            } else {
                args
            };
            if args.iter().any(|word| word.text.contains(HIDDEN_WORD)) {
                state.hidden_code = true;
                return true;
            }
            return if args.iter().all(|word| word.literal().is_ok()) {
                reserved(
                    &args
                        .iter()
                        .map(|word| word.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                    depth + 1,
                    state,
                    Some(facts),
                    piped,
                )
            } else {
                let hidden = facts.markers || args.iter().any(|word| facts.names.used_by(word));
                state.hidden_code |= hidden;
                let text = args
                    .iter()
                    .map(|word| word.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                hidden || unread_shell_code(&text, depth, state, Some(facts), piped)
            };
        }
        // Bun is a package manager too; read its install words before its code.
        if matches!(name.as_str(), "npm" | "pnpm" | "yarn" | "bun")
            && args.iter().any(|word| {
                matches!(
                    word.text.as_str(),
                    "install" | "i" | "add" | "update" | "upgrade" | "up" | "link" | "ln"
                )
            })
            && names_core_package(args)
        {
            state.update = true;
            return true;
        }
        if let Some(kind) = code_runner(&name) {
            let name = runner_base(&name).to_string();
            let (code, encoded) = inline_code(&name, kind, args);
            if script_operand(&name, Some(kind), args) == Some(PROCESS_PATH)
                || redirects.iter().any(|(redirect, word)| {
                    *redirect == Redirect::Read && word.text == PROCESS_PATH
                })
            {
                state.hidden_code = true;
                return true;
            }
            if encoded
                || piped
                    && (code.is_empty() && stdin_code(&name, kind, args)
                        || kind == CodeRunner::PowerShell
                            && code.iter().any(|word| word.text == "-"))
            {
                state.hidden_code = true;
                return true;
            }
            if code.iter().any(|word| {
                if word.text.contains(HIDDEN_WORD) {
                    state.hidden_code = true;
                    return true;
                }
                if word.literal().is_err() {
                    let hidden = facts.markers || facts.names.used_by(word);
                    state.hidden_code |= hidden;
                    hidden
                        || kind == CodeRunner::Shell
                            && unread_shell_code(&word.text, depth, state, Some(facts), piped)
                } else if matches!(kind, CodeRunner::Shell | CodeRunner::Cmd) {
                    reserved(&word.text, depth + 1, state, Some(facts), piped)
                } else {
                    interpreter_code(word, state, facts)
                }
            }) {
                return true;
            }
            if redirects
                .iter()
                .filter(|(kind, _)| *kind == Redirect::Read)
                .any(|(_, word)| {
                    // A heredoc is data for a runner that reads its code from
                    // a script file. Any other runner may read it as code.
                    if word.text == HEREDOC_WORD {
                        let data = code.is_empty() && script_file_runner(&name, kind, args);
                        state.hidden_code |= !data;
                        return !data;
                    }
                    if word.literal().is_err() {
                        facts.markers
                            || facts.names.used_by(word)
                            || unread_shell_code(&word.text, depth, state, Some(facts), piped)
                    } else {
                        reserved(&word.text, depth + 1, state, Some(facts), piped)
                    }
                })
            {
                return true;
            }
            return code.is_empty()
                && facts.runs_written_script(&name, Some(kind), args, redirects);
        }
        match name.as_str() {
            "adlc-next" => {
                // The exact command-help form exits before any action or eval setup.
                if adlc_command_help(args) {
                    return false;
                }
                // Only the first verb can stop a run; a relayed handover answer
                // stays allowed. Global options each consume one value.
                let mut verb = args;
                while verb
                    .first()
                    .is_some_and(|word| matches!(word.text.as_str(), "--session" | "--run"))
                    && verb.len() >= 2
                {
                    verb = &verb[2..];
                }
                // A dynamic global-option value can split into additional argv
                // words before the apparent verb, so the verb is not established.
                // These CLI options exit before eval setup or any run operation.
                let read_only = verb.first().is_some_and(|word| {
                    word.literal().is_ok()
                        && matches!(
                            word.text.as_str(),
                            "help" | "--help" | "-h" | "--version" | "-V"
                        )
                });
                // A dynamic verb or global option value may hide `update`.
                // A literal verb with dynamic arguments is an update only when the verb is `update`.
                let unknown_verb = args[..args.len() - verb.len()]
                    .iter()
                    .any(|word| word.literal().is_err())
                    || verb.first().is_some_and(|word| word.literal().is_err());
                if unknown_verb
                    || (!read_only && args.iter().any(|word| word.literal().is_err()))
                    || args.iter().any(|word| {
                        word.text.contains(HIDDEN_WORD)
                            || (word.literal().is_err() && simple_variable(word).is_none())
                    })
                    || args.iter().any(|word| {
                        if !word.dollar {
                            return false;
                        }
                        facts.values.iter().any(|(name, values)| {
                            let names = Names::Some([name.clone()].into_iter().collect());
                            names.used_by(word)
                                && values.as_ref().is_some_and(|values| {
                                    values.iter().any(|value| {
                                        value
                                            .split_whitespace()
                                            .any(|part| matches!(part, "approve" | "stop"))
                                            || signing_markers(value)
                                    })
                                })
                        })
                    })
                {
                    state.variable_verb = true;
                    state.unknown_verb |= unknown_verb;
                    state.update |= !unknown_verb
                        && verb.first().is_some_and(|word| word.text == "update")
                        && !adlc_command_help(args);
                    return true;
                }
                if verb.first().is_some_and(|word| word.text == "stop")
                    || verb
                        .first()
                        .is_some_and(|word| matches!(word.text.as_str(), "dashboard" | "dash"))
                        && !verb[1..].iter().any(|word| {
                            word.literal().is_ok()
                                && matches!(word.text.as_str(), "--once" | "--json")
                        })
                {
                    state.stop = true;
                    return true;
                }
                // Only a person grants a run, in a terminal (contract §12, "Run grants").
                if verb.first().is_some_and(|word| word.text == "grant") {
                    state.grant = true;
                    return true;
                }
                // Only a person signs a remote archive, in a terminal (contract §7.1).
                if verb.first().is_some_and(|word| word.text == "archive") {
                    state.archive = true;
                    return true;
                }
                // Only a person reopens a finished run for a feedback round (contract §6).
                if verb.first().is_some_and(|word| word.text == "reopen") {
                    state.reopen = true;
                    return true;
                }
                // Only a person signs a remote answer to an owner question, in a terminal
                // (contract §7.1). Any `--remote` word makes the CLI sign, so any denies.
                if verb.first().is_some_and(|word| word.text == "answer")
                    && verb[1..]
                        .iter()
                        .any(|word| word.text == "--remote" || word.text.starts_with("--remote="))
                {
                    state.remote_answer = true;
                    return true;
                }
                // Shell completion calls the hidden verb on Tab; it is not an agent verb.
                if verb.first().is_some_and(|word| word.text == "__complete") {
                    state.completion = true;
                    return true;
                }
                // Claude Code starts the MCP server. From a tool call, its requests could
                // name any session, so the verb is not an agent verb (contract §8).
                if verb.first().is_some_and(|word| word.text == "mcp") {
                    state.mcp = true;
                    return true;
                }
                // A harness plugin starts the request interface. From a tool call, its
                // requests could name any session and reach owner ops, and its replies
                // carry the forward nonce that the agent must never see (contract §8).
                if verb.first().is_some_and(|word| word.text == "serve") {
                    state.serve = true;
                    return true;
                }
                // Claude Code runs the hooks. The `post-tool-use` hook submits the person's
                // prompt answers, so an agent command must not run it (contract §8).
                if verb.first().is_some_and(|word| word.text == "hook") {
                    state.hook = true;
                    return true;
                }
                // Every update form is reserved for the owner; the help form exits above.
                if verb.first().is_some_and(|word| word.text == "update") {
                    state.update = true;
                    return true;
                }
                args.iter().any(|word| word.text == "approve")
            }
            // Network clients can reach the harness server, which answers
            // approval prompts. Deny a request that names a reply endpoint.
            "curl" | "wget" | "http" | "https" | "xh" | "xhs" | "opencode" | "nc" | "ncat"
            | "netcat" | "socat" | "telnet" => {
                signing_markers(
                    &args
                        .iter()
                        .map(|word| word.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                ) || facts.markers && args.iter().any(|word| word.literal().is_err())
            }
            "git" => {
                facts.names.git_config()
                    || signing_git(args)
                    || program_config(args, state)
                    || git_rebase_exec(args)
                        .iter()
                        .any(|word| code_word(word, depth, state, facts, piped))
            }
            // Ssh runs its command words through a shell on the host, which may
            // be this machine. Command options run local or remote shell code.
            "ssh" => {
                let (codes, command) = ssh_codes(args);
                if codes
                    .iter()
                    .any(|word| code_word(word, depth, state, facts, piped))
                {
                    return true;
                }
                match joined_word(command) {
                    Some(line) => code_word(&line, depth, state, facts, piped),
                    // Without a command, the remote shell reads stdin as code.
                    None => {
                        let stdin =
                            piped || redirects.iter().any(|(kind, _)| *kind == Redirect::Read);
                        state.hidden_code |= stdin;
                        stdin
                    }
                }
            }
            "su" => su_codes(args)
                .iter()
                .any(|word| code_word(word, depth, state, facts, piped)),
            // Runuser runs its -c value as shell code, like su. With -u it runs
            // its operands as a program; without -u, the words after the user
            // go to the shell, and no command means the shell reads stdin.
            "runuser" => {
                let parts = runuser_parts(args);
                if parts
                    .codes
                    .iter()
                    .any(|word| code_word(word, depth, state, facts, piped))
                {
                    return true;
                }
                if parts.user_mode {
                    return program(&parts.operands, depth + 1, state, facts, piped, redirects);
                }
                let shell_args = parts.operands.get(1..).unwrap_or_default();
                if !parts.codes.is_empty() && shell_args.is_empty() {
                    return false;
                }
                program(
                    &shell_words(shell_args),
                    depth + 1,
                    state,
                    facts,
                    piped,
                    redirects,
                )
            }
            // Sg runs its command words through `sh -c`. With no command, it
            // starts a shell that reads stdin.
            "sg" => match sg_command(args) {
                Some(line) => code_word(&line, depth, state, facts, piped),
                None => program(&shell_words(&[]), depth + 1, state, facts, piped, redirects),
            },
            // Capsh runs the words after `--` through bash, and the words after
            // `==` through capsh again.
            "capsh" => {
                let Some(at) = args
                    .iter()
                    .position(|word| matches!(word.text.as_str(), "--" | "=="))
                else {
                    return false;
                };
                let runner = if args[at].text == "==" {
                    "capsh"
                } else {
                    "bash"
                };
                let mut words = vec![Word {
                    text: runner.into(),
                    ..Word::new()
                }];
                words.extend_from_slice(&args[at + 1..]);
                program(&words, depth + 1, state, facts, piped, redirects)
            }
            "busybox" => program(args, depth + 1, state, facts, piped, redirects),
            "." | "source" => {
                let hidden = script_operand(&name, None, args) == Some(PROCESS_PATH)
                    || piped
                        && args.first().is_some_and(|word| {
                            ["/dev/stdin", "/dev/fd/0", "/proc/self/fd/0", "-"]
                                .contains(&word.text.as_str())
                        });
                state.hidden_code |= hidden;
                hidden || facts.runs_written_script(&name, None, args, redirects)
            }
            "script"
                if script_codes(args).iter().any(|word| {
                    if word.text.contains(HIDDEN_WORD) {
                        state.hidden_code = true;
                        return true;
                    }
                    if word.literal().is_err() {
                        facts.markers
                            || facts.names.used_by(word)
                            || unread_shell_code(&word.text, depth, state, Some(facts), piped)
                    } else {
                        reserved(&word.text, depth + 1, state, Some(facts), piped)
                    }
                }) =>
            {
                true
            }
            "env"
                if env_split_codes(args).iter().any(|word| {
                    if word.literal().is_err() {
                        facts.markers
                            || facts.names.used_by(word)
                            || unread_shell_code(&word.text, depth, state, Some(facts), piped)
                    } else {
                        let options = wrapper_options("env", args, false);
                        let rest = args
                            .get(options.used..)
                            .unwrap_or_default()
                            .iter()
                            .map(|word| format!("'{}'", word.text.replace('\'', "'\\''")))
                            .collect::<Vec<_>>()
                            .join(" ");
                        reserved(
                            &format!("env {} {rest}", word.text),
                            depth + 1,
                            state,
                            Some(facts),
                            piped,
                        )
                    }
                }) =>
            {
                true
            }
            "alias" => args.iter().any(|word| {
                // An alias body runs as shell code wherever the alias is used.
                word.text.split_once('=').is_some_and(|(_, body)| {
                    code_word(
                        &Word {
                            text: body.into(),
                            ..word.clone()
                        },
                        depth,
                        state,
                        facts,
                        piped,
                    )
                })
            }),
            "find" | "gfind" | "bfs" => {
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
                        if program(&args[start..end], depth + 1, state, facts, piped, redirects) {
                            return true;
                        }
                        at = end.saturating_add(1);
                    } else {
                        at += 1;
                    }
                }
                false
            }
            "parallel" => {
                let rest = wrapped_program(&name, args);
                let split = rest
                    .iter()
                    .position(|word| {
                        matches!(word.text.as_str(), ":::" | "::::" | ":::+" | "::::+")
                    })
                    .unwrap_or(rest.len());
                let (template, inputs) = rest.split_at(split);
                if template.is_empty() {
                    // Without a command, each input is a shell command line.
                    if inputs.is_empty() && piped {
                        state.hidden_code = true;
                        return true;
                    }
                    let mut from_file = false;
                    return inputs.iter().any(|word| {
                        if word.plain && word.text.starts_with(":::") {
                            from_file = word.text.starts_with("::::");
                            return false;
                        }
                        !from_file && code_word(word, depth, state, facts, piped)
                    });
                }
                // Parallel runs its command through a shell and appends inputs
                // to it. Inputs that supply the verb are unreadable here.
                let line = template
                    .iter()
                    .map(|word| word.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let supplied = line.split_whitespace().next().is_some_and(|first| {
                    program_key(&Word {
                        text: first.into(),
                        ..Word::new()
                    })
                    .is_some_and(|name| {
                        matches!(name.as_str(), "adlc-next" | "git") || code_runner(&name).is_some()
                    })
                });
                if supplied {
                    state.hidden_code = true;
                    return true;
                }
                code_word(
                    &Word {
                        text: line,
                        ..template[0].clone()
                    },
                    depth,
                    state,
                    facts,
                    piped,
                ) || program(template, depth + 1, state, facts, piped, redirects)
            }
            "expect" => {
                // Expect runs Tcl. Its `-c` code gets the text-marker check of
                // other interpreters; code from stdin is unreadable.
                let mut at = 0;
                let mut script = false;
                while let Some(word) = args.get(at) {
                    match word.text.as_str() {
                        "-c" => {
                            if let Some(code) = args.get(at + 1)
                                && interpreter_code(code, state, facts)
                            {
                                return true;
                            }
                            at += 2;
                        }
                        "-D" => at += 2,
                        "-f" => {
                            script = args.get(at + 1).is_some_and(|word| word.text != "-");
                            break;
                        }
                        "--" => {
                            script = args.get(at + 1).is_some_and(|word| word.text != "-");
                            break;
                        }
                        text if text.starts_with('-') && text != "-" => at += 1,
                        _ => {
                            script = word.text != "-";
                            break;
                        }
                    }
                }
                let stdin = !script
                    && (piped
                        || args.iter().any(|word| word.text == "-")
                        || redirects.iter().any(|(kind, _)| *kind == Redirect::Read));
                state.hidden_code |= stdin;
                stdin
            }
            "cargo" => {
                // `cargo install` of the core replaces an installed adlc-next.
                if cargo_subcommand(args) == Some("install") && names_core_package(args) {
                    state.update = true;
                    return true;
                }
                // `cargo run` runs this workspace's binary unless it names
                // another one; read its program arguments as adlc-next's.
                let Some(at) = args
                    .iter()
                    .position(|word| matches!(word.text.as_str(), "run" | "r"))
                else {
                    return false;
                };
                if cargo_subcommand(args) != Some(args[at].text.as_str()) {
                    return false;
                }
                let run = &args[at + 1..];
                let end = run
                    .iter()
                    .position(|word| word.text == "--")
                    .unwrap_or(run.len());
                let mut other = false;
                for (index, word) in run[..end].iter().enumerate() {
                    let text = word.text.as_str();
                    let named = if let Some(value) = text.strip_prefix("--bin=") {
                        Some(value)
                    } else if text == "--bin" {
                        run.get(index + 1).map(|word| word.text.as_str())
                    } else {
                        None
                    };
                    other |= text == "--example" || text.starts_with("--example=");
                    other |= named.is_some_and(|value| {
                        word.literal().is_ok()
                            && program_key(&Word {
                                text: value.into(),
                                ..Word::new()
                            })
                            .is_some_and(|name| name != "adlc-next")
                    });
                }
                if other {
                    return false;
                }
                let mut words = vec![Word {
                    text: "adlc-next".into(),
                    ..Word::new()
                }];
                words.extend_from_slice(run.get(end + 1..).unwrap_or_default());
                program(&words, depth + 1, state, facts, piped, redirects)
            }
            // A package manager can install the core's npm package in place of the core.
            "npm" | "pnpm" | "yarn" | "bun"
                if args.iter().any(|word| {
                    matches!(
                        word.text.as_str(),
                        "install" | "i" | "add" | "update" | "upgrade" | "up" | "link" | "ln"
                    )
                }) && names_core_package(args) =>
            {
                state.update = true;
                true
            }
            "env" | "command" | "exec" | "sudo" | "nice" | "timeout" | "nohup" | "xargs"
            | "script" | "stdbuf" | "arch" | "caffeinate" | "setsid" | "doas" | "unbuffer"
            | "chronic" | "flock" | "watch" | "npx" | "bunx" | "pkexec" | "chroot" | "unshare"
            | "nsenter" | "chpst" | "setpriv" => {
                // These start a shell when no program follows their options.
                if matches!(name.as_str(), "pkexec" | "chroot" | "unshare" | "nsenter")
                    && wrapped_program(&name, args).is_empty()
                {
                    return program(&shell_words(&[]), depth + 1, state, facts, piped, redirects);
                }
                if matches!(name.as_str(), "flock" | "npx" | "bunx")
                    && wrapper_options(&name, args, false)
                        .code
                        .iter()
                        .any(|word| code_word(word, depth, state, facts, piped))
                {
                    return true;
                }
                if name == "flock"
                    && let rest = wrapped_program(&name, args)
                    && rest
                        .first()
                        .is_some_and(|word| matches!(word.text.as_str(), "-c" | "--command"))
                {
                    return rest
                        .get(1)
                        .is_some_and(|word| code_word(word, depth, state, facts, piped));
                }
                // Watch runs its words through `sh -c` unless `-x` is given.
                if name == "watch" {
                    let rest = wrapped_program(&name, args);
                    if let Some(first) = rest.first() {
                        let line = rest
                            .iter()
                            .map(|word| word.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        if code_word(
                            &Word {
                                text: line,
                                ..first.clone()
                            },
                            depth,
                            state,
                            facts,
                            piped,
                        ) {
                            return true;
                        }
                    }
                }
                if matches!(name.as_str(), "npx" | "bunx")
                    && let Some(first) = wrapped_program(&name, args).first()
                {
                    // A package spec may carry a scope and a version.
                    let package = first.text.rsplit('/').next().unwrap_or_default();
                    let package = match package.rsplit_once('@') {
                        Some((base, _)) if !base.is_empty() => base,
                        _ => package,
                    };
                    let mut words = vec![Word {
                        text: package.into(),
                        ..first.clone()
                    }];
                    words.extend_from_slice(&wrapped_program(&name, args)[1..]);
                    return program(&words, depth + 1, state, facts, piped, redirects);
                }
                if name == "sudo"
                    && wrapper_options(&name, args, false).invalid_timeout
                    && facts.markers
                {
                    return true;
                }
                let wrapped = wrapped_program(&name, args);
                let supplied = name == "xargs"
                    && wrapped.first().and_then(program_key).is_some_and(|name| {
                        matches!(name.as_str(), "adlc-next" | "git") || code_runner(&name).is_some()
                    });
                if supplied {
                    state.hidden_code = true;
                    return true;
                }
                program(wrapped, depth + 1, state, facts, piped, redirects)
                    || name == "script"
                        && program(
                            wrapped_program_reading(&name, args, true),
                            depth + 1,
                            state,
                            facts,
                            piped,
                            redirects,
                        )
            }
            _ if name.starts_with("git-") => {
                let mut git_args = vec![Word {
                    text: name[4..].into(),
                    ..Word::new()
                }];
                git_args.extend_from_slice(args);
                facts.names.git_config()
                    || signing_git(&git_args)
                    || program_config(&git_args, state)
                    || git_rebase_exec(&git_args)
                        .iter()
                        .any(|word| code_word(word, depth, state, facts, piped))
            }
            _ => false,
        }
    }
    /// Shell code held in one word, such as a wrapper's command option.
    fn code_word(
        word: &Word,
        depth: usize,
        state: &mut SigningRead,
        facts: &SigningFacts,
        piped: bool,
    ) -> bool {
        if word.text.contains(HIDDEN_WORD) {
            state.hidden_code = true;
            return true;
        }
        if word.literal().is_err() {
            let hidden = facts.markers || facts.names.used_by(word);
            state.hidden_code |= hidden;
            hidden || unread_shell_code(&word.text, depth, state, Some(facts), piped)
        } else {
            reserved(&word.text, depth + 1, state, Some(facts), piped)
        }
    }
    /// Code for an interpreter that the guard does not parse: reserved text markers.
    /// Inline code may name an executable by absolute path, so path separators
    /// split words. The markers are conservative.
    fn interpreter_code(word: &Word, state: &mut SigningRead, facts: &SigningFacts) -> bool {
        if word.text.contains(HIDDEN_WORD) {
            state.hidden_code = true;
            return true;
        }
        if word.literal().is_err() {
            let hidden = facts.markers || facts.names.used_by(word);
            state.hidden_code |= hidden;
            return hidden;
        }
        let code = word.text.replace(['/', '\\'], " ");
        let stop = stop_markers(&code) || dashboard_markers(&code);
        state.stop |= stop;
        let update = update_markers(&code);
        state.update |= update;
        let completion = code.contains("__complete");
        state.completion |= completion;
        let mcp = mcp_markers(&code);
        state.mcp |= mcp;
        let serve = serve_markers(&code);
        state.serve |= serve;
        let hook = hook_markers(&code);
        state.hook |= hook;
        stop || update || completion || mcp || serve || hook || signing_markers(&word.text)
    }
    let mut state = SigningRead {
        shell,
        ..SigningRead::default()
    };
    let reserved = reserved(command, 0, &mut state, None, false);
    (reserved, state)
}

pub(crate) fn names_eval_variable(command: &str) -> bool {
    names_variable(command, "ADLC_NEXT_EVAL")
}

/// Whether a command names `ADLC_NEXT_GRANT`. Only the process that starts the core sets
/// a launch grant (contract §12, "Run grants").
pub(crate) fn names_grant_variable(command: &str) -> bool {
    names_variable(command, "ADLC_NEXT_GRANT")
}

/// Variables that name a file or a program that the core reads, runs or replaces: the
/// list of repositories, the personal settings and the `gh` executable. Only the process
/// that starts the core sets them (contract §8, "Launch paths").
pub(crate) const LAUNCH_PATH_VARIABLES: [&str; 3] =
    ["ADLC_NEXT_REPOS", "ADLC_NEXT_SETTINGS", "ADLC_NEXT_GH"];

/// Whether a command names one of [`LAUNCH_PATH_VARIABLES`].
pub(crate) fn names_launch_path_variable(command: &str) -> bool {
    LAUNCH_PATH_VARIABLES
        .iter()
        .any(|variable| names_variable(command, variable))
}

/// The quote-removed words of each simple command in `command`, with the files
/// of its redirects at the end. Each word says whether the shell expands it,
/// through an unquoted `$` or a leading `~`. `None` when the reader cannot read
/// the text.
pub(crate) fn quote_removed_commands(command: &str) -> Option<Vec<Vec<(String, bool)>>> {
    let commands = tokenise(command).and_then(split_commands).ok()?;
    Some(
        commands
            .into_iter()
            .map(|command| {
                command
                    .words
                    .into_iter()
                    .chain(command.redirects.into_iter().map(|(_, file)| file))
                    .map(|word| {
                        let expands = word.dollar || word.tilde;
                        (word.text, expands)
                    })
                    .collect()
            })
            .collect(),
    )
}

fn names_variable(command: &str, variable: &str) -> bool {
    let names = |s: &str| s.to_ascii_uppercase().contains(variable);
    names(command)
        || tokenise(command).is_ok_and(|tokens| {
            tokens
                .iter()
                .any(|token| matches!(token, Token::Word(word) if word.literal().is_ok_and(&names)))
        })
}

fn signing_git(args: &[Word]) -> bool {
    let mut i = 0;
    while i < args.len() && args[i].text.starts_with('-') {
        let config = if matches!(args[i].text.as_str(), "-c" | "--config-env") {
            args.get(i + 1).map(|w| w.text.as_str())
        } else {
            args[i]
                .text
                .strip_prefix("-c")
                .or_else(|| args[i].text.strip_prefix("--config-env="))
        };
        if config.is_some_and(|value| {
            value
                .split_once('=')
                .is_some_and(|(key, _)| signing_config_key(key))
        }) {
            return true;
        }
        if [
            "-c",
            "-C",
            "--git-dir",
            "--work-tree",
            "--namespace",
            "--config-env",
        ]
        .contains(&args[i].text.as_str())
        {
            i += 1;
        }
        i += 1;
    }
    let Some(sub) = args.get(i) else {
        return false;
    };
    if sub.literal().is_err() {
        return true;
    }
    let name = sub.text.to_ascii_lowercase();
    let args = &args[i + 1..];
    match name.as_str() {
        "commit-tree" | "fast-import" | "receive-pack" => true,
        "update-ref" | "symbolic-ref" => {
            let mut refs = 0;
            let mut skip = false;
            args.iter().any(|word| {
                if skip {
                    skip = false;
                    return false;
                }
                if word.text == "-m" {
                    skip = true;
                    return false;
                }
                if word.text == "--stdin" {
                    return true;
                }
                if word.text.starts_with('-') {
                    return false;
                }
                refs += 1;
                word.text.to_ascii_lowercase().contains("refs/adlc/")
                    || word.literal().is_err() && (refs == 1 || name == "symbolic-ref")
            })
        }
        "push" | "fetch" | "pull" | "send-pack" => args.iter().any(|word| {
            word.text.to_ascii_lowercase().contains("refs/adlc/")
                || signing_refspec(&word.text)
                || word.literal().is_err() && word.text.contains(':')
        }),
        "hash-object" => {
            let writes = args.iter().any(|word| short_flag(&word.text, 'w'));
            writes
                && args.iter().enumerate().any(|(i, word)| {
                    word.text == "--literally"
                        || word.text == "-t"
                            && args
                                .get(i + 1)
                                .is_some_and(|word| ["commit", "tag"].contains(&word.text.as_str()))
                        || word.text.starts_with('-')
                            && !word.text.starts_with("--")
                            && word
                                .text
                                .find('t')
                                .is_some_and(|at| ["commit", "tag"].contains(&&word.text[at + 1..]))
                })
        }
        "config" => {
            let reads = args
                .iter()
                .any(|word| word.text.starts_with("--get") || word.text == "--list")
                || args
                    .first()
                    .is_some_and(|word| ["get", "list"].contains(&word.text.as_str()));
            !reads
                && args.iter().any(|word| {
                    signing_config_key(&word.text)
                        || signing_markers(&word.text)
                        || signing_refspec(&word.text)
                })
        }
        _ => {
            // Read-only commands and ordinary porcelain cannot publish a
            // certificate ref. In particular, commit messages remain content.
            let ordinary = GIT_READ_ONLY.contains(&name.as_str())
                || [
                    "cat-file",
                    "for-each-ref",
                    "show-ref",
                    "ls-tree",
                    "ls-remote",
                    "rev-list",
                    "describe",
                    "name-rev",
                    "merge-base",
                    "verify-commit",
                    "shortlog",
                    "range-diff",
                    "add",
                    "rm",
                    "mv",
                    "restore",
                    "checkout",
                    "switch",
                    "reset",
                    "clean",
                    "commit",
                    "tag",
                    "branch",
                    "merge",
                    "revert",
                    "cherry-pick",
                    "rebase",
                    "stash",
                    "init",
                    "clone",
                    "worktree",
                    "bisect",
                    "am",
                    "apply",
                    "reflog",
                    "gc",
                    "prune",
                    "repack",
                    "maintenance",
                    "remote",
                    "status",
                ]
                .contains(&name.as_str());
            !ordinary
                && args
                    .iter()
                    .any(|word| word.text.to_ascii_lowercase().contains("refs/adlc"))
        }
    }
}

/// Global git options that take the next word as their value.
const GIT_VALUED_GLOBALS: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
];

/// The shell commands that `git rebase -x`/`--exec` runs after each commit.
fn git_rebase_exec(args: &[Word]) -> Vec<Word> {
    let mut i = 0;
    while args.get(i).is_some_and(|word| word.text.starts_with('-')) {
        let valued = GIT_VALUED_GLOBALS.contains(&args[i].text.as_str());
        i += 1 + usize::from(valued);
    }
    if args
        .get(i)
        .is_none_or(|word| !word.text.eq_ignore_ascii_case("rebase"))
    {
        return Vec::new();
    }
    let mut code = Vec::new();
    let mut at = i + 1;
    while let Some(word) = args.get(at) {
        let text = word.text.as_str();
        at += 1;
        if text == "--" {
            break;
        }
        if let Some(value) = text.strip_prefix("--exec=") {
            code.push(Word {
                text: value.into(),
                ..word.clone()
            });
        } else if text == "--exec" {
            code.extend(args.get(at).cloned());
            at += 1;
        } else if !text.starts_with("--")
            && text.starts_with('-')
            && let Some(x) = text.find('x')
        {
            let tail = &text[x + 1..];
            if tail.is_empty() {
                code.extend(args.get(at).cloned());
                at += 1;
            } else {
                code.push(Word {
                    text: tail.into(),
                    ..word.clone()
                });
            }
        }
    }
    code
}

/// Words joined into one command line, as a program that runs its operands
/// through a shell sees them. `None` when there are no words.
fn joined_word(words: &[Word]) -> Option<Word> {
    let first = words.first()?;
    Some(Word {
        text: words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        dollar: words.iter().any(|word| word.dollar),
        glob: words.iter().any(|word| word.glob),
        tilde: words.iter().any(|word| word.tilde),
        ..first.clone()
    })
}

/// Ssh option values that may hold shell code, and the remote command words.
/// OpenSSH reads options before and after the host operand. Every `-o` value
/// is read as code, which covers `RemoteCommand`, `LocalCommand`
/// and `ProxyCommand`.
fn ssh_codes(args: &[Word]) -> (Vec<Word>, &[Word]) {
    const VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let mut codes = Vec::new();
    let mut host = false;
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        if text == "--" {
            i += 1;
            if !host && args.get(i).is_some() {
                i += 1;
            }
            break;
        }
        if !text.starts_with('-') || text == "-" {
            if host {
                break;
            }
            host = true;
            i += 1;
            continue;
        }
        i += 1;
        for (at, letter) in text.char_indices().skip(1) {
            if VALUED.contains(letter) {
                let tail = &text[at + letter.len_utf8()..];
                let value = if tail.is_empty() {
                    i += 1;
                    args.get(i - 1).cloned()
                } else {
                    Some(Word {
                        text: tail.into(),
                        ..word.clone()
                    })
                };
                if letter == 'o'
                    && let Some(value) = value
                {
                    let setting = value.text.trim_start();
                    let at = setting
                        .find(|c: char| c == '=' || c.is_whitespace())
                        .unwrap_or(setting.len());
                    codes.push(Word {
                        text: setting[at..]
                            .trim_start_matches(|c: char| c == '=' || c.is_whitespace())
                            .into(),
                        ..value
                    });
                }
                break;
            }
        }
    }
    (codes, args.get(i..).unwrap_or_default())
}

/// The shell code that `su` runs: the `-c`, `--command` and `--session-command`
/// values anywhere on the line, since su reads options after the user too.
fn su_codes(args: &[Word]) -> Vec<Word> {
    const VALUED: &str = "cgGsw";
    let mut code = Vec::new();
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        i += 1;
        if text.starts_with("--") {
            let (key, value) = text
                .split_once('=')
                .map_or((text, None), |(key, value)| (key, Some(value)));
            let command = matches!(key, "--command" | "--session-command");
            let valued = command
                || matches!(
                    key,
                    "--group" | "--supp-group" | "--shell" | "--whitelist-environment"
                );
            let value = match value {
                Some(value) => Some(Word {
                    text: value.into(),
                    ..word.clone()
                }),
                None if valued => {
                    i += 1;
                    args.get(i - 1).cloned()
                }
                None => None,
            };
            if command {
                code.extend(value);
            }
        } else if text.starts_with('-') {
            for (at, letter) in text.char_indices().skip(1) {
                if VALUED.contains(letter) {
                    let tail = &text[at + letter.len_utf8()..];
                    let value = if tail.is_empty() {
                        i += 1;
                        args.get(i - 1).cloned()
                    } else {
                        Some(Word {
                            text: tail.into(),
                            ..word.clone()
                        })
                    };
                    if letter == 'c' {
                        code.extend(value);
                    }
                    break;
                }
            }
        }
    }
    code
}

/// A shell program word followed by `args`, for wrappers that start a shell.
fn shell_words(args: &[Word]) -> Vec<Word> {
    let mut words = vec![Word {
        text: "sh".into(),
        ..Word::new()
    }];
    words.extend_from_slice(args);
    words
}

/// What runuser runs: its command option values, its operands, and whether
/// `-u` selected the mode that runs the operands as a program. Like su, it
/// reads options after operands until `--`.
#[derive(Default)]
struct RunuserParts {
    codes: Vec<Word>,
    operands: Vec<Word>,
    user_mode: bool,
}

fn runuser_parts(args: &[Word]) -> RunuserParts {
    const VALUED: &str = "cgGsuw";
    let mut parts = RunuserParts::default();
    let mut i = 0;
    while let Some(word) = args.get(i) {
        let text = word.text.as_str();
        i += 1;
        if text == "--" {
            parts.operands.extend_from_slice(&args[i..]);
            break;
        }
        if text.starts_with("--") {
            let (key, value) = text
                .split_once('=')
                .map_or((text, None), |(key, value)| (key, Some(value)));
            let command = matches!(key, "--command" | "--session-command");
            let user = key == "--user";
            let valued = command
                || user
                || matches!(
                    key,
                    "--group" | "--supp-group" | "--shell" | "--whitelist-environment"
                );
            let value = match value {
                Some(value) => Some(Word {
                    text: value.into(),
                    ..word.clone()
                }),
                None if valued => {
                    i += 1;
                    args.get(i - 1).cloned()
                }
                None => None,
            };
            parts.user_mode |= user;
            if command {
                parts.codes.extend(value);
            }
        } else if text.starts_with('-') && text != "-" {
            for (at, letter) in text.char_indices().skip(1) {
                if VALUED.contains(letter) {
                    let tail = &text[at + letter.len_utf8()..];
                    let value = if tail.is_empty() {
                        i += 1;
                        args.get(i - 1).cloned()
                    } else {
                        Some(Word {
                            text: tail.into(),
                            ..word.clone()
                        })
                    };
                    parts.user_mode |= letter == 'u';
                    if letter == 'c' {
                        parts.codes.extend(value);
                    }
                    break;
                }
            }
        } else if text != "-" {
            parts.operands.push(word.clone());
        }
    }
    parts
}

/// The command line that `sg [-] group [-c] command` passes to `sh -c`.
fn sg_command(args: &[Word]) -> Option<Word> {
    let mut rest = args;
    if rest.first().is_some_and(|word| word.text == "-") {
        rest = &rest[1..];
    }
    rest = rest.get(1..).unwrap_or_default();
    if rest.first().is_some_and(|word| word.text == "-c") {
        rest = &rest[1..];
    }
    joined_word(rest)
}

/// Records an agent `git config` write that can name a program, then reports it.
fn program_config(args: &[Word], state: &mut SigningRead) -> bool {
    let found = git_program_config_write(args);
    state.program_config |= found;
    found
}

/// A persistent `git config` write that can store a program key (`program_config_key`).
///
/// Unset and remove forms cannot introduce a value, so they stay allowed. Reads stay
/// allowed. Edit forms are refused, because the guard cannot read what the editor
/// writes. `-c`, `--config-env` and `GIT_CONFIG_*` last for one git process only, and
/// the core's trusted git never inherits them, so they are not persistent writes.
fn git_program_config_write(args: &[Word]) -> bool {
    let mut i = 0;
    while i < args.len() && args[i].text.starts_with('-') {
        if [
            "-c",
            "-C",
            "--git-dir",
            "--work-tree",
            "--namespace",
            "--config-env",
        ]
        .contains(&args[i].text.as_str())
        {
            i += 1;
        }
        i += 1;
    }
    if !args
        .get(i)
        .is_some_and(|sub| sub.text.eq_ignore_ascii_case("config"))
    {
        return false;
    }
    let args = &args[i + 1..];
    let verb = args
        .first()
        .map(|word| word.text.to_ascii_lowercase())
        .filter(|verb| {
            [
                "get",
                "list",
                "set",
                "unset",
                "rename-section",
                "remove-section",
                "edit",
            ]
            .contains(&verb.as_str())
        });
    let verb = verb.as_deref();
    // Split options from operands. Words after `--` are operands. An option that
    // takes a value consumes the next word. Git accepts a unique prefix of a long
    // option, such as `--com` for `--comment`, so a prefix counts as that option.
    let mut flags = Vec::new();
    let mut operands = Vec::new();
    let mut every_flag = Vec::new();
    let mut at = usize::from(verb.is_some());
    let mut after_dashes = false;
    while at < args.len() {
        let text = args[at].text.as_str();
        if !after_dashes && text == "--" {
            after_dashes = true;
        } else if !after_dashes && text.starts_with('-') && text.len() > 1 {
            every_flag.push(text);
            let takes_value = text == "-f"
                || text.len() >= 3
                    && !text.contains('=')
                    && [
                        "--file",
                        "--blob",
                        "--type",
                        "--default",
                        "--comment",
                        "--value",
                        "--url",
                    ]
                    .iter()
                    .any(|name| name.starts_with(text));
            if takes_value {
                // The value may itself look like an option, such as `-e`.
                if let Some(value) = args.get(at + 1) {
                    every_flag.push(value.text.as_str());
                }
                at += 1;
            } else {
                flags.push(text);
            }
        } else {
            operands.push(&args[at]);
        }
        at += 1;
    }
    let long = |words: &[&str], name: &str, shortest: usize| {
        words.iter().any(|word| {
            let text = word.split('=').next().unwrap_or_default();
            text.len() >= shortest && name.starts_with(text)
        })
    };
    // A short option group such as `-le`. `-f` takes the rest as its value.
    let short = |words: &[&str], flag: char| {
        words.iter().any(|word| {
            word.len() > 1
                && word.starts_with('-')
                && !word.starts_with("--")
                && word[1..]
                    .chars()
                    .take_while(|&c| c != 'f')
                    .any(|c| c == flag)
        })
    };
    // Edit is checked on every option-like word, so a misread value never hides it.
    if verb == Some("edit") || long(&every_flag, "--edit", 3) || short(&every_flag, 'e') {
        return true;
    }
    if verb == Some("rename-section") || long(&flags, "--rename-section", 5) {
        return args.iter().any(|word| {
            let section = word.text.to_ascii_lowercase();
            ["gpg", "core", "credential"].iter().any(|name| {
                section == *name
                    || section
                        .strip_prefix(name)
                        .is_some_and(|rest| rest.starts_with('.'))
            })
        });
    }
    // Reads and removals come from parsed options only. A misread option value
    // then counts as a write, which refuses more.
    let reads = matches!(verb, Some("get" | "list"))
        || flags
            .iter()
            .any(|word| word.starts_with("--get") || *word == "--list")
        || short(&flags, 'l');
    let removes = matches!(verb, Some("unset" | "remove-section"))
        || long(&flags, "--unset-all", 5)
        || long(&flags, "--remove-section", 5);
    if reads || removes {
        return false;
    }
    // The first operand is the key. A key the guard cannot read is refused.
    operands.first().is_some_and(|key| key.literal().is_err())
        || args.iter().any(|word| program_config_key(&word.text))
}

/// A git config key that names a program that git or the core's signer runs later.
///
/// Git compares section and key names without case. The subsection keeps its case in
/// git, but the guard compares it without case too, which refuses more.
fn program_config_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "core.sshcommand"
        || key == "gpg.ssh.defaultkeycommand"
        || key.starts_with("gpg.") && key.ends_with(".program")
        || key.starts_with("credential.") && key.ends_with(".helper")
}

fn signing_config_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["alias.", "include.", "includeif."]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

fn signing_refspec(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.split_once(':').is_some_and(|(_, destination)| {
        destination.contains("refs/adlc/")
            || destination
                .split_once('*')
                .is_some_and(|(prefix, _)| "refs/adlc/".starts_with(prefix))
    })
}

fn short_flag(text: &str, flag: char) -> bool {
    text.starts_with('-') && !text.starts_with("--") && text[1..].contains(flag)
}

fn env_split_codes(args: &[Word]) -> Vec<Word> {
    wrapper_options("env", args, false).code
}

/// util-linux script permutes options past its output-file operand. Keep the
/// BSD wrapped-program reading separate from this code-option scan.
fn script_codes(args: &[Word]) -> Vec<Word> {
    let mut code = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i].text == "--" {
            break;
        }
        let options = wrapper_options("script", &args[i..], false);
        i += options.used.max(1);
        code.extend(options.code);
    }
    code
}

/// The literal program after a supported wrapper's options. Command strings
/// passed to shells or script are checked separately by reserved_signing.
fn wrapped_program<'a>(name: &str, args: &'a [Word]) -> &'a [Word] {
    wrapped_program_reading(name, args, false)
}

fn wrapped_program_reading<'a>(name: &str, args: &'a [Word], script_t_value: bool) -> &'a [Word] {
    let mut i = wrapper_options(name, args, script_t_value).used;
    // timeout takes a duration; BSD script takes an output file before its
    // command. Neither operand is the program that will execute.
    // Chroot takes the new root directory before its command.
    if matches!(name, "timeout" | "script" | "flock" | "chroot") {
        i += 1;
    }
    if matches!(name, "env" | "sudo" | "doas") {
        while args.get(i).is_some_and(|w| w.text.contains('=')) {
            i += 1;
        }
    }
    args.get(i..).unwrap_or_default()
}

fn wrapper_valued_options(name: &str) -> &'static [&'static str] {
    match name {
        "env" => &[
            "-u",
            "--unset",
            "-C",
            "--chdir",
            "-a",
            "--argv0",
            "-S",
            "--split-string",
            "-P",
        ],
        "exec" => &["-a"],
        "sudo" => &[
            "-u",
            "--user",
            "-g",
            "--group",
            "-C",
            "--close-from",
            "-D",
            "--chdir",
            "-h",
            "--host",
            "-p",
            "--prompt",
            "-U",
            "--other-user",
            "-r",
            "--role",
            "-t",
            "--type",
            "-T",
            "--command-timeout",
            "-R",
            "--chroot",
        ],
        "stdbuf" => &["-i", "--input", "-o", "--output", "-e", "--error"],
        "arch" => &["-arch"],
        "caffeinate" => &["-t", "-w"],
        "nice" => &["-n", "--adjustment"],
        "timeout" => &["-k", "--kill-after", "-s", "--signal"],
        "doas" => &["-u", "-C"],
        "flock" => &[
            "-w",
            "--wait",
            "--timeout",
            "-E",
            "--conflict-exit-code",
            "-c",
            "--command",
        ],
        "watch" => &["-n", "--interval", "-q", "--equexit"],
        "npx" => &[
            "-p",
            "--package",
            "-c",
            "--call",
            "-w",
            "--workspace",
            "--registry",
            "--cache",
            "--userconfig",
        ],
        "bunx" => &["-p", "--package"],
        "pkexec" => &["--user"],
        "chroot" => &["--userspec", "--groups"],
        "unshare" => &[
            "-S",
            "--setuid",
            "-G",
            "--setgid",
            "-R",
            "--root",
            "-w",
            "--wd",
            "--propagation",
            "--setgroups",
            "--map-user",
            "--map-group",
            "--map-users",
            "--map-groups",
            "--monotonic",
            "--boottime",
            "--load-interp",
        ],
        "nsenter" => &[
            "-t",
            "--target",
            "-S",
            "--setuid",
            "-G",
            "--setgid",
            "-N",
            "--net-socket",
            "--wdns",
        ],
        "chpst" => &[
            "-u", "-U", "-b", "-e", "-/", "-C", "-n", "-l", "-L", "-m", "-d", "-o", "-p", "-f",
            "-c", "-r", "-t",
        ],
        "setpriv" => &[
            "--ruid",
            "--euid",
            "--reuid",
            "--rgid",
            "--egid",
            "--regid",
            "--groups",
            "--inh-caps",
            "--ambient-caps",
            "--bounding-set",
            "--securebits",
            "--pdeathsig",
            "--selinux-label",
            "--apparmor-profile",
            "--landlock-access",
            "--landlock-rule",
            "--seccomp-filter",
        ],
        "parallel" => &[
            "-j",
            "--jobs",
            "-P",
            "--max-procs",
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "--eof",
            "-I",
            "--replace",
            "-L",
            "--max-lines",
            "-n",
            "--max-args",
            "-N",
            "-S",
            "--sshlogin",
            "--slf",
            "--sshloginfile",
            "--tmpdir",
            "--results",
            "--joblog",
            "--timeout",
            "--delay",
            "--retries",
            "-C",
            "--colsep",
            "--halt",
            "--memfree",
            "--load",
            "--nice",
            "--tagstring",
            "--workdir",
            "--wd",
            "--env",
            "--block",
            "--header",
        ],
        "xargs" => &[
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "--eof",
            "-I",
            "--replace",
            "-L",
            "--max-lines",
            "-n",
            "--max-args",
            "-P",
            "--max-procs",
            "-s",
            "--max-chars",
            "--process-slot-var",
            "-J",
            "-R",
            "-S",
        ],
        "script" => &[
            "-c",
            "--command",
            "-O",
            "--log-out",
            "-I",
            "--log-in",
            "-B",
            "--log-io",
            "-T",
            "--log-timing",
            "-m",
            "--logging-format",
            "-E",
            "-o",
        ],
        _ => &[],
    }
}

#[derive(Default)]
struct WrapperOptions {
    used: usize,
    code: Vec<Word>,
    invalid_timeout: bool,
}

fn wrapper_options(name: &str, args: &[Word], script_t_value: bool) -> WrapperOptions {
    let valued = wrapper_valued_options(name);
    let mut result = WrapperOptions::default();
    while let Some(word) = args.get(result.used) {
        let text = word.text.as_str();
        if text == "--" {
            result.used += 1;
            break;
        }
        if !text.starts_with('-') || text == "-" {
            break;
        }
        result.used += 1;
        let mut options = Vec::new();
        if text.starts_with("--") || valued.contains(&text) && text.len() > 2 {
            let (option, attached) = text
                .split_once('=')
                .map_or((text, None), |(key, value)| (key, Some(value)));
            if valued.contains(&option) {
                options.push((option.to_string(), attached));
            }
        } else {
            for (at, letter) in text.char_indices().skip(1) {
                let option = format!("-{letter}");
                if valued.contains(&option.as_str())
                    || name == "script" && script_t_value && letter == 't'
                {
                    let tail = &text[at + letter.len_utf8()..];
                    options.push((option, (!tail.is_empty()).then_some(tail)));
                    break;
                }
            }
        }
        for (option, attached) in options {
            let value = if let Some(text) = attached {
                Some(Word {
                    text: text.into(),
                    ..word.clone()
                })
            } else {
                let value = args.get(result.used).cloned();
                result.used += 1;
                value
            };
            let Some(value) = value else { continue };
            if name == "env" && matches!(option.as_str(), "-S" | "--split-string")
                || matches!(name, "script" | "flock")
                    && matches!(option.as_str(), "-c" | "--command")
                || name == "npx" && matches!(option.as_str(), "-c" | "--call")
            {
                result.code.push(value.clone());
            }
            // A malformed timeout cannot establish a meaningful sudo command.
            // Do not reinterpret its attached value as another option letter.
            if name == "sudo"
                && matches!(option.as_str(), "-T" | "--command-timeout")
                && (value.text.is_empty()
                    || !value
                        .text
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'.'))
            {
                result.invalid_timeout = true;
            }
        }
    }
    result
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

/// Planning may inspect files, but not use assignments or a runner.
/// Git reads and redirects still pass the normal target checks.
pub(crate) fn read_only_programs(command: &str) -> bool {
    let Ok(commands) = tokenise(command).and_then(split_commands) else {
        return false;
    };
    commands.iter().all(|cmd| {
        let words = &cmd.words;
        if words.first().is_some_and(|w| w.assignment) {
            return false;
        }
        let Some(first) = words.first() else {
            return true;
        };
        let Ok(name) = program_name(first) else {
            return false;
        };
        (READ_ONLY.contains(&name) && !(name == "printf" && printf_may_assign(&words[1..])))
            || (READ_ONLY_FORMS.contains(&name)
                && literal_texts(&words[1..]).is_some_and(|texts| reads_only(name, &texts)))
            || (name == "git" && planning_git_read(words))
            || (name == "adlc-next" && adlc_help_or_version(&words[1..]))
    })
}

fn planning_git_read(words: &[Word]) -> bool {
    if words.iter().any(|word| word.literal().is_err()) {
        return false;
    }
    let mut i = 1;
    while let Some(word) = words.get(i) {
        match word.text.as_str() {
            "-P" | "--no-pager" | "--no-optional-locks" => i += 1,
            "-c" if words.get(i + 1).is_some_and(|setting| {
                !setting.ansi_escape && display_git_config(&setting.text)
            }) =>
            {
                i += 2;
            }
            "-C" if words
                .get(i + 1)
                .is_some_and(|dir| matches!(dir.text.as_str(), "" | ".")) =>
            {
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
    if !(GIT_READ_ONLY.contains(&sub)
        || (sub == "branch"
            && args.len() == 2
            && matches!(args[1].text.as_str(), "--show-current" | "--list"))
        || (sub == "worktree" && args.get(1).is_some_and(|word| word.text == "list")))
    {
        return false;
    }
    for (index, word) in args[1..].iter().enumerate() {
        let text = word.text.as_str();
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
        if let Some(option) = text.strip_prefix("--") {
            let name = option.split('=').next().unwrap_or(option);
            if !name.is_empty()
                && (["ext-diff", "textconv", "help", "output"]
                    .iter()
                    .any(|full| full.starts_with(name))
                    || (sub == "grep" && "open-files-in-pager".starts_with(name)))
            {
                return false;
            }
        } else if sub == "grep" && text.starts_with('-') && text.contains('O') {
            return false;
        }
    }
    true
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

/// A word of the command line, after quotes and escapes are read.
#[derive(Debug, Default, Clone)]
struct Word {
    text: String,
    /// The NAME= prefix was unquoted; quoting its value does not change this.
    assignment: bool,
    /// No quote or escape was used in the word.
    plain: bool,
    /// A `$` the shell would expand.
    dollar: bool,
    /// An unquoted `*`, `?`, `[`, `{` or `}`.
    glob: bool,
    /// The word starts with an unquoted `~`.
    tilde: bool,
    /// An unquoted `~` after `=` or `:` in an assignment value.
    assignment_tilde: bool,
    /// A path-character escape inside an unquoted `$'…'` segment.
    ansi_escape: bool,
    /// An unquoted `\` escape, which cmd reads as a folder separator.
    backslash: bool,
}

impl Word {
    fn new() -> Word {
        Word {
            plain: true,
            ..Word::default()
        }
    }

    /// The text of a word that the shell takes as it is, or why it does not.
    fn literal(&self) -> Result<&str, String> {
        if self.dollar || self.glob || self.tilde {
            Err(format!(
                "`{}` is expanded by the shell, so its files are not known",
                self.text
            ))
        } else {
            Ok(&self.text)
        }
    }
}

/// What separates two commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sep {
    Semi,
    Newline,
    And,
    Or,
    Pipe,
    Background,
}

/// A redirect operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Redirect {
    /// `>`, `>>`, `>|`, `&>`, `&>>`: the next word is written.
    Write,
    /// `>&`: the next word is written unless it is a descriptor or `-`.
    Duplicate,
    /// `<`, `<<<`, `<&`: nothing is written.
    Read,
}

#[derive(Debug)]
enum Token {
    Word(Word),
    Sep(Sep),
    Redirect(Redirect),
}

/// Why the expansion after a `$` can make bash read a variable's value as arithmetic,
/// or `None` when it cannot. `rest` is the text after the `$`. Bash evaluates the value
/// of a name in arithmetic, and a value such as `a[$(cmd)]` runs `cmd`. So the reader
/// refuses these forms (contract section 8, "Arithmetic in expansions"):
///
/// - `$[…]`, the legacy arithmetic form;
/// - a `${…}` array subscript other than `@`, `*` or a literal integer;
/// - a `${…}` substring offset or length that is not a literal integer;
/// - an indirect `${!NAME}`, other than the `${!NAME[@]}` and `${!PREFIX@}` lists;
/// - a `${…}` that does not start with a parameter name, or that does not close.
fn arithmetic_expansion(rest: impl Iterator<Item = char>) -> Option<&'static str> {
    const LEGACY: &str = "the legacy `$[…]` arithmetic form";
    const SUBSCRIPT: &str = "a `${…}` array subscript that is not `@`, `*` or a number";
    const SUBSTRING: &str = "a `${…}` substring offset or length that is not a number";
    const INDIRECT: &str = "an indirect `${!…}` expansion";
    const UNREAD: &str = "a `${…}` form that the core does not read";
    const QUOTED: &str = "a quote, a backtick or a lone `{` inside `${…}`";
    const PROMPT: &str = "a `${…@P}` prompt expansion, which runs the commands in a value";
    // The reader also reads a copy with quoted glob characters masked. Read them as
    // the characters that they mask.
    let mut rest = rest.map(|c| match c {
        '\u{1}' => '*',
        '\u{2}' => '?',
        '\u{3}' => '[',
        c => c,
    });
    // Bash removes a line continuation before it reads `$[` or `${`.
    loop {
        match rest.next() {
            Some('\\') if rest.next() == Some('\n') => {}
            Some('[') => return Some(LEGACY),
            Some('{') => break,
            _ => return None,
        }
    }
    // Read the whole body, nested `${…}` included. A quote, a backtick or a lone `{` in it
    // is refused: bash reads quotes inside `${…}` by its own rules, so the reader could
    // lose track of where a quote starts and ends, and of what the shell runs.
    let mut body = Vec::new();
    let mut closed = false;
    let mut depth = 0usize;
    let mut previous = None;
    let mut rest = rest.peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => {
                body.push(c);
                match rest.next() {
                    Some(escaped) => body.push(escaped),
                    None => break,
                }
                previous = None;
                continue;
            }
            '\'' | '"' | '`' => return Some(QUOTED),
            '{' if previous == Some('$') => depth += 1,
            '{' => return Some(QUOTED),
            '}' if depth == 0 => {
                closed = true;
                break;
            }
            '}' => depth -= 1,
            _ => {}
        }
        body.push(c);
        previous = Some(c);
    }
    let mut at = 0;
    let indirect = body.len() > 1 && body[0] == '!';
    if indirect || body.len() > 1 && body[0] == '#' {
        at = 1;
    }
    match body.get(at) {
        Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
            while body
                .get(at)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                at += 1;
            }
        }
        Some(c) if c.is_ascii_digit() => {
            while body.get(at).is_some_and(char::is_ascii_digit) {
                at += 1;
            }
        }
        Some('@' | '*' | '#' | '?' | '$' | '!' | '-') => at += 1,
        _ => return Some(UNREAD),
    }
    let mut list = false;
    if body.get(at) == Some(&'[') {
        let Some(end) = body[at + 1..].iter().position(|&c| c == ']') else {
            return Some(SUBSCRIPT);
        };
        let subscript: String = body[at + 1..at + 1 + end].iter().collect();
        let digits = subscript.strip_prefix('-').unwrap_or(&subscript);
        list = matches!(subscript.as_str(), "@" | "*");
        if !list && (digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit())) {
            return Some(SUBSCRIPT);
        }
        at += end + 2;
    }
    let after = &body[at..];
    if indirect {
        // `${!NAME[@]}` lists the keys of an array, and `${!PREFIX@}` lists names.
        let names = if list {
            after.is_empty()
        } else {
            matches!(after, ['@' | '*'])
        };
        return (!(closed && names)).then_some(INDIRECT);
    }
    let integers = |range: &[char]| {
        range
            .iter()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | ':'))
    };
    match after {
        _ if !closed => Some(UNREAD),
        [] => None,
        [':', '-' | '=' | '+' | '?', ..] => None,
        [':', range @ ..] => (!integers(range)).then_some(SUBSTRING),
        // `@P` expands a value as a prompt, which runs `$(…)` and arithmetic in it.
        ['@', 'Q' | 'E' | 'A' | 'K' | 'a' | 'k' | 'U' | 'u' | 'L'] => None,
        ['@', ..] => Some(PROMPT),
        ['-' | '=' | '+' | '?' | '#' | '%' | '/' | '^' | ',', ..] => None,
        _ => Some(UNREAD),
    }
}

/// Reads quotes, escapes and operators.
fn tokenise(command: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut word: Option<Word> = None;
    let mut chars = command.chars().peekable();

    fn flush(word: &mut Option<Word>, tokens: &mut Vec<Token>) {
        if let Some(done) = word.take() {
            tokens.push(Token::Word(done));
        }
    }

    // The digits before `>` or `<` name a descriptor, not a word.
    fn drop_descriptor(word: &mut Option<Word>, tokens: &mut Vec<Token>) {
        let is_descriptor = word.as_ref().is_some_and(|w| {
            w.plain && !w.text.is_empty() && w.text.bytes().all(|b| b.is_ascii_digit())
        });
        if is_descriptor {
            *word = None;
        } else {
            flush(word, tokens);
        }
    }

    while let Some(c) = chars.next() {
        match c {
            // Bash keeps a carriage return inside a word, so it is a word character here.
            ' ' | '\t' => flush(&mut word, &mut tokens),
            '\n' => {
                flush(&mut word, &mut tokens);
                tokens.push(Token::Sep(Sep::Newline));
            }
            '#' if word.is_none() => {
                while chars.peek().is_some_and(|&next| next != '\n') {
                    chars.next();
                }
            }
            '\\' => match chars.next() {
                None => return Err("the command ends with a backslash".into()),
                Some('\n') => {}
                Some(escaped) => {
                    let w = word.get_or_insert_with(Word::new);
                    w.plain = false;
                    w.backslash = true;
                    w.text.push(escaped);
                }
            },
            '\'' => {
                let w = word.get_or_insert_with(Word::new);
                w.plain = false;
                loop {
                    match chars.next() {
                        None => return Err("a single quote is never closed".into()),
                        Some('\'') => break,
                        Some(inside) => w.text.push(inside),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_with(Word::new);
                w.plain = false;
                loop {
                    match chars.next() {
                        None => return Err("a double quote is never closed".into()),
                        Some('"') => break,
                        Some('\\') => match chars.peek().copied() {
                            Some('\n') => {
                                chars.next();
                            }
                            Some(escaped @ ('"' | '\\' | '$' | '`')) => {
                                chars.next();
                                w.text.push(escaped);
                            }
                            _ => w.text.push('\\'),
                        },
                        Some('$') => {
                            if chars.peek() == Some(&'(') {
                                return Err("`$(`".into());
                            }
                            if let Some(why) = arithmetic_expansion(chars.clone()) {
                                return Err(why.into());
                            }
                            w.dollar = true;
                            w.text.push('$');
                        }
                        Some('`') => return Err("a backtick".into()),
                        Some(inside) => w.text.push(inside),
                    }
                }
            }
            '$' => {
                if chars.peek() == Some(&'(') {
                    return Err("`$(`".into());
                }
                if let Some(why) = arithmetic_expansion(chars.clone()) {
                    return Err(why.into());
                }
                let w = word.get_or_insert_with(Word::new);
                w.dollar = true;
                w.text.push('$');
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    w.plain = false;
                    loop {
                        match chars.next() {
                            None => return Err("a single quote is never closed".into()),
                            Some('\'') => break,
                            Some('\\') => {
                                w.text.push('\\');
                                let escaped =
                                    chars.next().ok_or("an ANSI-C escape is never closed")?;
                                w.ansi_escape |=
                                    matches!(escaped, '0'..='7' | 'x' | 'u' | 'U' | 'c' | '\\');
                                w.text.push(escaped);
                            }
                            Some(inside) => {
                                w.text.push(inside);
                            }
                        }
                    }
                }
            }
            '`' => return Err("a backtick".into()),
            '(' | ')' => return Err("a parenthesis".into()),
            '*' | '?' | '[' | '{' | '}' => {
                let w = word.get_or_insert_with(Word::new);
                w.glob = true;
                w.text.push(c);
            }
            '~' => {
                let starts_word = word.is_none();
                let w = word.get_or_insert_with(Word::new);
                w.tilde |= starts_word;
                w.assignment_tilde |= w.assignment
                    && w.text
                        .split_once('=')
                        .is_some_and(|(_, value)| value.is_empty() || value.ends_with(':'));
                w.text.push('~');
            }
            ';' => {
                flush(&mut word, &mut tokens);
                tokens.push(Token::Sep(Sep::Semi));
            }
            '|' => {
                flush(&mut word, &mut tokens);
                if matches!(chars.peek(), Some('|')) {
                    chars.next();
                    tokens.push(Token::Sep(Sep::Or));
                } else {
                    if matches!(chars.peek(), Some('&')) {
                        chars.next();
                    }
                    tokens.push(Token::Sep(Sep::Pipe));
                }
            }
            '&' => {
                flush(&mut word, &mut tokens);
                match chars.peek() {
                    Some('&') => {
                        chars.next();
                        tokens.push(Token::Sep(Sep::And));
                    }
                    Some('>') => {
                        chars.next();
                        if chars.peek() == Some(&'>') {
                            chars.next();
                        }
                        tokens.push(Token::Redirect(Redirect::Write));
                    }
                    _ => tokens.push(Token::Sep(Sep::Background)),
                }
            }
            '>' => {
                drop_descriptor(&mut word, &mut tokens);
                let kind = match chars.peek() {
                    Some('>') | Some('|') => {
                        chars.next();
                        Redirect::Write
                    }
                    Some('&') => {
                        chars.next();
                        Redirect::Duplicate
                    }
                    _ => Redirect::Write,
                };
                tokens.push(Token::Redirect(kind));
            }
            '<' => {
                drop_descriptor(&mut word, &mut tokens);
                let kind = match chars.peek() {
                    Some('<') => {
                        chars.next();
                        if chars.peek() == Some(&'<') {
                            chars.next();
                            Redirect::Read
                        } else {
                            return Err("a here-document".into());
                        }
                    }
                    Some('&') => {
                        chars.next();
                        Redirect::Read
                    }
                    // `<>` opens the file for reading and writing.
                    Some('>') => {
                        chars.next();
                        Redirect::Write
                    }
                    _ => Redirect::Read,
                };
                tokens.push(Token::Redirect(kind));
            }
            '=' => {
                let w = word.get_or_insert_with(Word::new);
                if w.plain && assignment_name(w.text.strip_suffix('+').unwrap_or(&w.text)) {
                    w.assignment = true;
                }
                w.text.push('=');
            }
            other => word.get_or_insert_with(Word::new).text.push(other),
        }
    }
    flush(&mut word, &mut tokens);
    Ok(tokens)
}

/// One simple command with its redirects, and the separators around it.
#[derive(Debug, Default)]
struct Command {
    words: Vec<Word>,
    redirects: Vec<(Redirect, Word)>,
    before: Option<Sep>,
    after: Option<Sep>,
}

/// The number of words that a literal GNU `timeout` prefix takes at the start of
/// `words`: the program name, its options and the duration. `None` when any of them is
/// not literal, an option is unknown, the duration is not a plain number with an
/// optional `s`, `m`, `h` or `d` suffix, or no command follows. Then the caller keeps
/// the words, and the command stays unknown.
fn timeout_prefix_len(words: &[Word]) -> Option<usize> {
    let literal = |at: usize| {
        words
            .get(at)
            .filter(|word| !word.ansi_escape && !word.assignment)
            .and_then(|word| word.literal().ok())
    };
    if program_name(words.first()?).ok()? != "timeout" || words[0].literal().is_err() {
        return None;
    }
    let duration = |text: &str| {
        let number = text.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(text);
        let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
        !whole.is_empty()
            && whole.len() <= 9
            && fraction.len() <= 9
            && whole.bytes().all(|b| b.is_ascii_digit())
            && !fraction.is_empty()
            && fraction.bytes().all(|b| b.is_ascii_digit())
    };
    let signal = |text: &str| {
        !text.is_empty() && text.len() <= 16 && text.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let mut at = 1;
    loop {
        let text = literal(at)?;
        match text {
            "--" => {
                at += 1;
                break;
            }
            "--preserve-status" | "--foreground" | "-v" | "--verbose" => at += 1,
            "-s" | "--signal" if literal(at + 1).is_some_and(signal) => at += 2,
            "-k" | "--kill-after" if literal(at + 1).is_some_and(duration) => at += 2,
            _ if text.starts_with('-') => {
                let attached = |prefixes: &[&str], check: &dyn Fn(&str) -> bool| {
                    prefixes
                        .iter()
                        .any(|prefix| text.strip_prefix(prefix).is_some_and(check))
                };
                if attached(&["--signal=", "-s"], &signal)
                    || attached(&["--kill-after=", "-k"], &duration)
                {
                    at += 1;
                } else {
                    return None;
                }
            }
            _ => break,
        }
    }
    if !literal(at).is_some_and(duration) {
        return None;
    }
    at += 1;
    // Only programs whose reading needs no wrapper rules lose the prefix: test runners,
    // git and the read-only programs. A builtin such as `cd` does not move the shell under
    // `timeout`, and a wrapped `cp`, `mv` or link keeps its own denial (contract section 8).
    let program = literal(at)?;
    let name = normalized_program_name(program);
    (!program.contains(['/', '\\'])
        && (is_runner(name)
            || name == "git"
            || READ_ONLY.contains(&name)
            || READ_ONLY_FORMS.contains(&name)))
    .then_some(at)
}

/// `cmd` without a literal `timeout` prefix of [`timeout_prefix_len`], after any
/// leading assignments. The assignments stay, since `timeout` passes them on.
fn without_timeout(mut cmd: Command) -> Command {
    let assignments = cmd.words.len() - skip_assignments(&cmd.words).len();
    if let Some(len) = timeout_prefix_len(&cmd.words[assignments..]) {
        cmd.words.drain(assignments..assignments + len);
    }
    cmd
}

fn split_commands(tokens: Vec<Token>) -> Result<Vec<Command>, String> {
    let mut commands = Vec::new();
    let mut current = Command::default();
    let mut before = None;
    let mut tokens = tokens.into_iter();
    while let Some(token) = tokens.next() {
        match token {
            Token::Word(word) => current.words.push(word),
            Token::Redirect(kind) => match tokens.next() {
                Some(Token::Word(file)) => current.redirects.push((kind, file)),
                _ => return Err("a redirect with no file after it".into()),
            },
            Token::Sep(sep) => {
                if !current.words.is_empty() || !current.redirects.is_empty() {
                    current.before = before;
                    current.after = Some(sep);
                    commands.push(std::mem::take(&mut current));
                }
                before = Some(sep);
            }
        }
    }
    if !current.words.is_empty() || !current.redirects.is_empty() {
        current.before = before;
        commands.push(current);
    }
    Ok(commands)
}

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

fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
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

/// On parse errors, only visible backslashes other than LF continuations count.
pub(crate) fn has_unquoted_backslash(command: &str) -> bool {
    match tokenise(command) {
        Ok(tokens) => tokens
            .iter()
            .any(|token| matches!(token, Token::Word(word) if word.backslash)),
        Err(_) => command
            .match_indices('\\')
            .any(|(at, _)| !command[at + 1..].starts_with('\n')),
    }
}

/// On parse errors, an ANSI-C opener followed by a backslash still counts.
pub(crate) fn has_ansi_escape(command: &str) -> bool {
    match tokenise(command) {
        Ok(tokens) => tokens
            .iter()
            .any(|token| matches!(token, Token::Word(word) if word.ansi_escape)),
        Err(_) => command
            .split_once("$'")
            .is_some_and(|(_, rest)| rest.contains('\\')),
    }
}

#[cfg(test)]
mod escape_fallback_tests {
    #[test]
    fn tokenise_errors_only_flag_escapes_visible_in_the_raw_text() {
        for (command, backslash, ansi) in [
            ("echo $(date)", false, false),
            ("echo $(date) \\\n", false, false),
            ("echo $(date) \\\r\n", true, false),
            ("echo $(date) \\", true, false),
            ("touch $'\\057tmp\\057x' \\", true, true),
            ("echo $(date) $'unfinished\\", true, true),
            ("echo $(date) \\ $'unfinished", true, false),
        ] {
            assert!(super::tokenise(command).is_err(), "{command}");
            assert_eq!(
                super::has_unquoted_backslash(command),
                backslash,
                "{command}"
            );
            assert_eq!(super::has_ansi_escape(command), ansi, "{command}");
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
            git_writer = parsed.get(1).is_some_and(|word| {
                matches!(word.text.as_str(), "rm" | "mv" | "restore" | "checkout")
            });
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
                if program_name(&words[0])? == "git"
                    && let Some(sub) = words.get(1)
                    && matches!(sub.text.as_str(), "restore" | "checkout")
                {
                    let restore = git_restore(&sub.text, &words[2..])?;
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

/// The families of variables that change the code a program loads at start-up, as
/// "Start-up variables in steps that are not broad" in contract section 8 lists them.
/// Each entry is a family name, its exact names and its name prefixes.
pub const START_UP_VARIABLES: [(&str, &[&str], &[&str]); 4] = [
    (
        "a dynamic-loader variable",
        &["GCONV_PATH"],
        &["LD_", "DYLD_"],
    ),
    ("the program search path", &["PATH"], &[]),
    (
        "a shell start-up variable",
        &[
            "BASH_ENV",
            "ENV",
            "ZDOTDIR",
            "SHELLOPTS",
            "BASHOPTS",
            "PROMPT_COMMAND",
            "PS4",
        ],
        &["BASH_FUNC_"],
    ),
    (
        "an interpreter or runner option variable",
        &[
            "NODE_OPTIONS",
            "NODE_PATH",
            "NPM_CONFIG_NODE_OPTIONS",
            "NPM_CONFIG_SCRIPT_SHELL",
            "PYTHONPATH",
            "PYTHONSTARTUP",
            "PYTHONHOME",
            "PYTHONUSERBASE",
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
        &["PERL5"],
    ),
];

/// The family of a start-up variable, without regard to letter case, or `None` when
/// `name` is not one.
fn start_up_family(name: &str) -> Option<&'static str> {
    let name = name.trim_end_matches('+').to_ascii_uppercase();
    START_UP_VARIABLES
        .iter()
        .find(|(_, exact, prefixes)| {
            exact.contains(&name.as_str()) || prefixes.iter().any(|prefix| name.starts_with(prefix))
        })
        .map(|(family, _, _)| *family)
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

/// The first start-up variable that a shell line sets, with its family, or `None`
/// (contract section 8, "Start-up variables in steps that are not broad").
///
/// A variable counts when the line sets it in front of a command, in a command of its
/// own, through `env`, or through a builtin such as `export`. The check reads every
/// command of the line, whatever its program. A line that the reader cannot read, or
/// one with a command substitution, is read as text: any `NAME=` of the list counts.
pub fn start_up_assignment(command: &str) -> Option<(String, &'static str)> {
    let as_text = || {
        let upper = command.to_ascii_uppercase();
        let bytes = upper.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
            if ident(bytes[at]) && (at == 0 || !ident(bytes[at - 1])) {
                let end = (at..bytes.len())
                    .find(|&i| !ident(bytes[i]))
                    .unwrap_or(bytes.len());
                let name = &upper[at..end];
                let rest = &upper[end..];
                if (rest.starts_with('=') || rest.starts_with("+="))
                    && let Some(family) = start_up_family(name)
                {
                    return Some((name.to_string(), family));
                }
                at = end;
            } else {
                at += 1;
            }
        }
        None
    };
    if ["$(", "`", "<(", ">("]
        .iter()
        .any(|marker| command.contains(marker))
    {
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
            let name = word
                .text
                .split_once('=')
                .map_or(word.text.as_str(), |(name, _)| name);
            let counts = if word.text.contains('=') {
                word.assignment || names_env || builtin
            } else {
                builtin
            };
            if counts && let Some(family) = start_up_family(name) {
                return Some((name.trim_end_matches('+').to_string(), family));
            }
        }
    }
    None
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
            return directory && matches!(text, "rm" | "mv" | "restore" | "checkout");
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
                writer |= matches!(word, "rm" | "mv" | "restore" | "checkout");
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
                    .map(|word| format!("'{}'", word.text.replace('\'', "'\\''")))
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

#[derive(Clone)]
struct TransferOperands {
    sources: Vec<String>,
    bsd_operands: Vec<String>,
    destination: String,
    folder: bool,
    no_directory: bool,
    backup_suffix: Option<String>,
    keeps_links: bool,
    parents: bool,
    recursive: bool,
    moving: bool,
    target_directory: bool,
    follows_source_links: bool,
}

#[derive(Clone, Copy)]
enum Dereference {
    Keep,
    Sources,
    All,
}

impl TransferOperands {
    fn source_folders(
        &self,
        root: Option<&str>,
        cwd: &Option<String>,
        earlier_command: bool,
    ) -> Result<Vec<bool>, ReadError> {
        self.sources
            .iter()
            .map(|source| {
                if !self.recursive || self.destination.is_empty() {
                    return Ok(true);
                }
                source_is_folder(
                    root,
                    cwd,
                    source,
                    self.follows_source_links,
                    earlier_command,
                )
            })
            .collect()
    }

    fn subtrees(&self, folders: &[bool]) -> Vec<String> {
        if !self.recursive {
            return Vec::new();
        }
        // Uncertain options retain every literal operand, not a guessed dest.
        if self.destination.is_empty() {
            return self.sources.clone();
        }
        let sources: Vec<_> = self
            .sources
            .iter()
            .zip(folders)
            .filter_map(|(source, folder)| folder.then_some(source))
            .collect();
        if sources.is_empty() {
            return Vec::new();
        }
        let mut paths = Vec::new();
        if self.no_directory {
            paths.push(self.destination.clone());
        } else if self.parents {
            paths.extend(sources.iter().flat_map(|source| self.places(source)));
        } else {
            if self.sources.len() == 1 && !self.target_directory {
                paths.push(self.destination.clone());
            }
            for source in &sources {
                let name = source
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("");
                // Keep . and .. in the joined path: resolution checks both
                // text and disk parents rather than losing a symlink's parent.
                paths.push(format!("{}/{name}", self.destination.trim_end_matches('/')));
                if source.ends_with('/') || source.ends_with("/.") {
                    paths.push(self.destination.clone());
                }
            }
        }
        if self.moving {
            paths.extend(sources.into_iter().cloned());
        }
        paths
    }

    fn write_destinations(
        &self,
        root: Option<&str>,
        cwd: &Option<String>,
        folders: &[bool],
        earlier_command: bool,
    ) -> Result<Vec<Target>, ReadError> {
        let mut paths = Vec::new();
        for (source, folder) in self.sources.iter().zip(folders) {
            if *folder {
                if self.folder {
                    paths.extend(self.places(source).iter().map(|raw| target(raw, cwd)));
                } else {
                    paths.push(target(&self.destination, cwd));
                }
            } else if self.no_directory || self.parents {
                paths.extend(self.places(source).iter().map(|raw| target(raw, cwd)));
            } else {
                // Unlike a folder transfer, a file writes one concrete entry,
                // not every path below the destination folder.
                let folders = if self.folder {
                    vec![target(&self.destination, cwd)]
                } else {
                    destination_is_folder(root, cwd, &self.destination, earlier_command)?
                };
                if !folders.is_empty() {
                    let name = source
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or("");
                    for folder in folders {
                        paths.push(target(
                            &format!("{}/{name}", folder.raw.trim_end_matches('/')),
                            &folder.cwd,
                        ));
                    }
                } else {
                    paths.push(target(&self.destination, cwd));
                }
            }
        }
        Ok(paths)
    }

    fn places(&self, source: &str) -> Vec<String> {
        if self.parents {
            let mut source = source;
            while let Some(rest) = source.strip_prefix("./") {
                source = rest;
            }
            return vec![format!(
                "{}/{source}",
                self.destination.trim_end_matches('/')
            )];
        }
        let mut paths = Vec::new();
        if !self.folder {
            paths.push(self.destination.clone());
        }
        if !self.no_directory {
            let name = source
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            paths.push(format!("{}/{name}", self.destination.trim_end_matches('/')));
        }
        paths
    }

    fn carried(&self, cwd: &Option<String>) -> Vec<Carried> {
        self.sources
            .iter()
            .map(|source| Carried {
                source: target(source, cwd),
                places: self
                    .places(source)
                    .iter()
                    .map(|raw| target(raw, cwd))
                    .collect(),
            })
            .collect()
    }

    fn destinations(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for source in &self.sources {
            for path in self.places(source) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        paths
    }

    fn backup_destinations(&self, root: Option<&str>, cwd: &Option<String>) -> Vec<String> {
        if !self.folder
            && !self.no_directory
            && let Some(root) = root
            && let Ok(meta) = std::fs::metadata(
                std::path::Path::new(root)
                    .join(cwd.as_deref().unwrap_or(""))
                    .join(&self.destination),
            )
        {
            if !meta.is_dir() {
                return vec![self.destination.clone()];
            }
            return self
                .sources
                .iter()
                .map(|source| {
                    let name = source
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .unwrap_or("");
                    format!("{}/{name}", self.destination.trim_end_matches('/'))
                })
                .collect();
        }
        // No root or no entry on disk: either file or folder form may run.
        self.destinations()
    }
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

fn sets_backup_environment(command: &Command) -> bool {
    let words = if command
        .words
        .first()
        .is_some_and(|word| word.text == "export")
    {
        &command.words[1..]
    } else {
        &command.words[..]
    };
    for word in words {
        let Some((name, _)) = word.text.split_once('=') else {
            break;
        };
        if matches!(
            name.trim_end_matches('+'),
            "SIMPLE_BACKUP_SUFFIX" | "VERSION_CONTROL"
        ) {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct Backups {
    requested: bool,
    control: Option<bool>,
    suffix: Option<String>,
}

impl Backups {
    fn control(&mut self, value: Option<&str>) -> Result<(), String> {
        self.control = Some(match value {
            None | Some("" | "simple" | "never") => true,
            Some("none" | "off") => false,
            _ => return Err("backup numbers depend on disk contents; use --backup=simple with an explicit suffix".into()),
        });
        Ok(())
    }

    fn suffix(&mut self, value: String) -> Result<(), String> {
        if value.is_empty() {
            return Err("the backup suffix is empty; give --suffix a plain nonempty value".into());
        }
        self.requested = true;
        // GNU uses the default suffix when a supplied suffix contains a slash.
        self.suffix = Some(if value.contains('/') {
            "~".into()
        } else {
            value
        });
        Ok(())
    }

    fn simple_suffix(self) -> Option<String> {
        self.control
            .unwrap_or(self.requested)
            .then(|| self.suffix.unwrap_or_else(|| "~".into()))
    }
}

#[derive(Clone, Copy)]
enum TransferOption {
    Flag,
    Value,
    OptionalValue,
    Directory,
    Mkdir,
}

fn long_transfer_option(program: &str, option: &str) -> Option<TransferOption> {
    use TransferOption::*;
    if program == "git" {
        return matches!(
            option,
            "--force" | "--dry-run" | "--verbose" | "--skip-errors" | "--sparse"
        )
        .then_some(Flag);
    }
    match option {
        "--target-directory" => Some(Directory),
        "--suffix" => Some(Value),
        "--backup" => Some(OptionalValue),
        "--verbose" | "--no-target-directory" | "--help" | "--version" => Some(Flag),
        "--force" | "--interactive" | "--no-clobber" if matches!(program, "cp" | "mv") => {
            Some(Flag)
        }
        "--update" if matches!(program, "cp" | "mv") => Some(OptionalValue),
        "--archive"
        | "--link"
        | "--symbolic-link"
        | "--recursive"
        | "--no-dereference"
        | "--dereference"
        | "--parents"
        | "--one-file-system"
        | "--remove-destination"
        | "--strip-trailing-slashes"
        | "--copy-contents"
        | "--debug"
            if program == "cp" =>
        {
            Some(Flag)
        }
        "--no-preserve" | "--sparse" if program == "cp" => Some(Value),
        "--preserve" | "--reflink" if program == "cp" => Some(OptionalValue),
        "--strip-trailing-slashes" | "--exchange" | "--no-copy" | "--debug" | "--context"
            if program == "mv" =>
        {
            Some(Flag)
        }
        "--context" if matches!(program, "cp" | "install") => Some(OptionalValue),
        "--directory" if program == "install" => Some(Mkdir),
        "--mode" | "--owner" | "--group" | "--strip-program" if program == "install" => Some(Value),
        "--compare" | "--preserve-timestamps" | "--strip" | "--preserve-context" | "--debug"
            if program == "install" =>
        {
            Some(Flag)
        }
        _ => None,
    }
}

fn short_transfer_option(program: &str, flag: char) -> Option<TransferOption> {
    use TransferOption::*;
    if program == "git" {
        return "fnvk".contains(flag).then_some(Flag);
    }
    match flag {
        'S' => Some(Value),
        't' => Some(Directory),
        'b' | 'v' | 'T' => Some(Flag),
        'd' if program == "install" => Some(Mkdir),
        'm' | 'o' | 'g' if program == "install" => Some(Value),
        c if program == "cp" && "aRrfinpdHLPulsxZ".contains(c) => Some(Flag),
        c if program == "mv" && "finuZ".contains(c) => Some(Flag),
        c if program == "install" && "cCDpsZ".contains(c) => Some(Flag),
        _ => None,
    }
}

/// Broad scans only block wrapped copies whose options can carry links.
pub(crate) fn copy_may_carry_links<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(word) = args.next() {
        if word == "--" {
            break;
        }
        if word.starts_with("--") {
            let (name, value) = word
                .split_once('=')
                .map_or((word, None), |(name, value)| (name, Some(value)));
            if matches!(
                name,
                "--recursive" | "--archive" | "--no-dereference" | "--link" | "--symbolic-link"
            ) || name == "--preserve"
                && value.is_some_and(|value| {
                    value.split(',').any(|part| matches!(part, "links" | "all"))
                })
            {
                return true;
            }
            if value.is_none()
                && matches!(
                    long_transfer_option("cp", name),
                    Some(TransferOption::Value | TransferOption::Directory)
                )
            {
                args.next();
            }
        } else if let Some(cluster) = word.strip_prefix('-') {
            for (at, flag) in cluster.char_indices() {
                if "rRaPdls".contains(flag) {
                    return true;
                }
                if matches!(
                    short_transfer_option("cp", flag),
                    Some(TransferOption::Value | TransferOption::Directory)
                ) {
                    if at + flag.len_utf8() == cluster.len() {
                        args.next();
                    }
                    break;
                }
            }
        }
    }
    false
}

/// Unknown options may consume words that look like other options. Preserve
/// the old path checks and every literal operand, including skipped values.
fn conservative_transfer(program: &str, args: &[Word], paths: &[String]) -> TransferOperands {
    let mut sources = paths.to_vec();
    let mut options_end = false;
    for word in args {
        let Ok(text) = word.literal() else { continue };
        if !options_end && text == "--" {
            options_end = true;
            continue;
        }
        let candidate = if options_end || !text.starts_with('-') || text == "-" {
            Some(text)
        } else {
            text.split_once('=')
                .map(|(_, value)| value)
                .filter(|value| !value.is_empty())
        };
        if let Some(path) = candidate
            && !sources.iter().any(|source| source == path)
        {
            sources.push(path.into());
        }
    }
    TransferOperands {
        sources,
        bsd_operands: Vec::new(),
        destination: String::new(),
        folder: false,
        no_directory: false,
        backup_suffix: None,
        keeps_links: true,
        parents: false,
        recursive: matches!(program, "cp" | "mv" | "git"),
        moving: matches!(program, "mv" | "git"),
        target_directory: false,
        follows_source_links: false,
    }
}

/// Destination folders receive files; they do not carry their own contents away.
fn transfer_operands(
    words: &[Word],
    paths: &[String],
) -> Result<Option<TransferOperands>, ReadError> {
    let program = program_name(&words[0])?;
    let args = match program {
        "cp" | "mv" | "install" => &words[1..],
        "git" if words.get(1).is_some_and(|word| word.text == "mv") => &words[2..],
        _ => return Ok(None),
    };
    let operands = args;
    let mut args = args.iter();
    let mut files = Vec::new();
    let mut first_file = None;
    let mut late_dash = false;
    let mut directory = None;
    let mut mkdir = false;
    let mut options_end = false;
    let mut uncertain = false;
    let mut no_directory = false;
    let mut parents = false;
    let mut backups = Backups::default();
    let mut keeps_links = matches!(program, "mv" | "git");
    let mut recursive = matches!(program, "mv" | "git");
    let mut hard_links = false;
    let mut dereference = None;
    while let Some(word) = args.next() {
        let text = word.text.as_str();
        late_dash |= matches!(program, "cp" | "mv") && !files.is_empty() && text.starts_with('-');
        if options_end || !text.starts_with('-') || text == "-" {
            match word.literal() {
                Ok(path) => {
                    first_file.get_or_insert(operands.len() - args.len() - 1);
                    files.push(path.to_string());
                }
                Err(_) => uncertain = true,
            }
        } else if text == "--" {
            options_end = true;
        } else if text.starts_with("--") {
            let (name, value) = text
                .split_once('=')
                .map_or((text, None), |(name, value)| (name, Some(value)));
            if program != "git"
                && !files.is_empty()
                && ["--target-directory", "--no-target-directory"]
                    .iter()
                    .any(|option| option.starts_with(name))
            {
                // Some hosts stop reading options at the first operand.
                uncertain = true;
            }
            let Some(kind) = long_transfer_option(program, name) else {
                if program != "git"
                    && ["--backup", "--suffix"]
                        .iter()
                        .any(|option| option.starts_with(name))
                {
                    return Err("the backup option is abbreviated; spell out --backup and --suffix so their writes can be checked".into());
                }
                uncertain = true;
                continue;
            };
            if value.is_some() && matches!(kind, TransferOption::Flag | TransferOption::Mkdir) {
                uncertain = true;
                continue;
            }
            if program != "git" {
                match name {
                    "--backup" => {
                        word.literal()?;
                        backups.control(value)?;
                    }
                    "--no-target-directory" => no_directory = true,
                    "--parents" => parents = true,
                    _ => {}
                }
            }
            if program == "cp" {
                recursive |= matches!(name, "--archive" | "--recursive");
                match name {
                    "--archive" | "--no-dereference" => dereference = Some(Dereference::Keep),
                    "--dereference" => dereference = Some(Dereference::All),
                    "--recursive" => keeps_links = true,
                    "--link" => hard_links = true,
                    _ => {}
                }
            }
            match kind {
                TransferOption::Mkdir => mkdir = true,
                TransferOption::Directory => {
                    directory = match value {
                        Some(value) => attached(word, value).ok(),
                        None => args
                            .next()
                            .and_then(|word| word.literal().ok())
                            .map(str::to_string),
                    };
                    uncertain |= directory.as_deref().is_none_or(str::is_empty);
                }
                TransferOption::Value if name == "--suffix" => {
                    let suffix = match value {
                        Some(value) => attached(word, value)?,
                        None => args
                            .next()
                            .ok_or("the backup suffix is missing; give --suffix a plain value")?
                            .literal()?
                            .to_string(),
                    };
                    backups.suffix(suffix)?;
                }
                TransferOption::Value if value.is_none() => uncertain |= args.next().is_none(),
                _ => {}
            }
        } else if let Some(cluster) = text.strip_prefix('-') {
            for (at, flag) in cluster.char_indices() {
                let rest = &cluster[at + flag.len_utf8()..];
                if program != "git" {
                    uncertain |= !files.is_empty() && matches!(flag, 't' | 'T');
                    match flag {
                        'b' => backups.control(None)?,
                        'T' => no_directory = true,
                        _ => {}
                    }
                }
                if program == "cp" {
                    recursive |= matches!(flag, 'a' | 'r' | 'R');
                    match flag {
                        'P' | 'a' | 'd' => dereference = Some(Dereference::Keep),
                        'H' => dereference = Some(Dereference::Sources),
                        'L' => dereference = Some(Dereference::All),
                        'R' | 'r' => keeps_links = true,
                        'l' => hard_links = true,
                        _ => {}
                    }
                }
                match short_transfer_option(program, flag) {
                    Some(TransferOption::Mkdir) => mkdir = true,
                    Some(TransferOption::Directory) => {
                        directory = if rest.is_empty() {
                            args.next()
                                .and_then(|word| word.literal().ok())
                                .map(str::to_string)
                        } else {
                            attached(word, rest).ok()
                        };
                        uncertain |= directory.as_deref().is_none_or(str::is_empty);
                        break;
                    }
                    Some(TransferOption::Value) if flag == 'S' => {
                        let suffix = if rest.is_empty() {
                            args.next()
                                .ok_or("the backup suffix is missing; give -S a plain value")?
                                .literal()?
                                .to_string()
                        } else {
                            attached(word, rest)?
                        };
                        backups.suffix(suffix)?;
                        break;
                    }
                    Some(TransferOption::Value) => {
                        if rest.is_empty() {
                            uncertain |= args.next().is_none();
                        }
                        break;
                    }
                    None => uncertain = true,
                    _ => {}
                }
            }
        }
    }
    let backup_suffix = backups.simple_suffix();
    if backup_suffix.is_some() && (uncertain || parents) {
        return Err("the backup destinations are not known; use plain copy or move options with an explicit simple suffix".into());
    }
    // BSD stops reading options at the first file. Keep these possible operands
    // alongside the GNU reading, including option values and a later `--`.
    let bsd_operands = if late_dash {
        operands[first_file.unwrap()..]
            .iter()
            .map(|word| word.literal().map(str::to_string))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    if uncertain {
        let mut transfer = conservative_transfer(program, operands, paths);
        transfer.bsd_operands = bsd_operands;
        return Ok(Some(transfer));
    }
    if mkdir {
        return Ok(None);
    }
    let target_directory = directory.is_some();
    let (destination, folder) = if let Some(dir) = directory {
        (dir, true)
    } else if let Some(dest) = files.pop() {
        let folder = files.len() > 1 || matches!(dest.rsplit('/').next(), Some("" | "." | ".."));
        (dest, folder)
    } else {
        return Ok(None);
    };
    if parents
        && files.iter().any(|source| {
            source.starts_with('/')
                || has_drive(source)
                || source.split('/').any(|part| part == "..")
        })
    {
        return Err(ReadError::Link("--parents with an absolute source or a `..` segment has unsupported destinations; use a repository-relative source without `..`, or copy without --parents in a separate command".into()));
    }
    if no_directory && (files.len() > 1 || target_directory || parents) {
        return Err("the destination is both a folder and -T; name one file or remove -T".into());
    }
    let folder = !no_directory && (folder || parents);
    Ok(Some(TransferOperands {
        sources: files,
        bsd_operands,
        destination,
        folder,
        no_directory,
        backup_suffix,
        // BSD hard-link copies can keep symlinks even with -L. Checking the
        // carried links also guards GNU copies that hard-link their targets.
        // -H follows operand links, but links inside a copied folder stay links.
        keeps_links: hard_links
            || dereference.map_or(keeps_links, |mode| !matches!(mode, Dereference::All)),
        parents,
        recursive,
        moving: matches!(program, "mv" | "git"),
        target_directory,
        follows_source_links: matches!(dereference, Some(Dereference::Sources | Dereference::All)),
    }))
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

#[cfg(test)]
mod carry_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn file_children_use_only_the_destination_spellings_that_are_folders() {
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src/a/b", "repo/src/a/dest"],
                "files": ["repo/src/dest"],
                "symlinks": [{"path": "repo/src/ab", "target": "a/b"}]
            }
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        let transfer = transfer("cp file dest");
        let cwd = Some("src/ab/..".into());
        assert_eq!(
            transfer
                .write_destinations(Some(root), &cwd, &[false], false)
                .unwrap(),
            vec![target("dest/file", &Some("src/a".into()))],
        );
        std::fs::remove_file(std::path::Path::new(root).join("src/dest")).unwrap();
        std::fs::create_dir(std::path::Path::new(root).join("src/dest")).unwrap();
        assert_eq!(
            transfer
                .write_destinations(Some(root), &cwd, &[false], false)
                .unwrap(),
            vec![
                target("dest/file", &Some("src/a".into())),
                target("src/dest/file", &None),
            ],
        );
        std::fs::remove_dir(std::path::Path::new(root).join("src/a/dest")).unwrap();
        std::fs::write(std::path::Path::new(root).join("src/a/dest"), "").unwrap();
        assert_eq!(
            transfer
                .write_destinations(Some(root), &cwd, &[false], false)
                .unwrap(),
            vec![target("src/dest/file", &None)],
        );
    }

    #[test]
    fn recursive_hard_link_sources_keep_their_working_folder() {
        let mut input = serde_json::json!({"fixture": {"dirs": ["repo/work/tests/unit"]}});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        for command in ["cp -rl tests/unit src/u", "cp --link -R tests/unit src/u"] {
            let line = read_checked(command, Some("work"), root.to_str()).unwrap();
            assert_eq!(
                line.commands[0].hard_link_sources,
                vec![target("tests/unit", &Some("work".into()))]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn folder_checks_keep_logical_cd_through_a_root_alias() {
        let mut input = serde_json::json!({"fixture": {
            "dirs": ["repo/src/a/b", "repo/src/folder"],
            "symlinks": [
                {"path": "repo/src/ab", "target": "a/b"},
                {"path": "alias", "target": "repo"}
            ]
        }});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let real = fixture.path.canonicalize().unwrap().join("repo");
        let alias = fixture.path.canonicalize().unwrap().join("alias");
        for (root, cd_root) in [(&real, &alias), (&alias, &real)] {
            let cwd = Some(format!("{}/src/ab/..", cd_root.display()));
            assert!(source_is_folder(root.to_str(), &cwd, "folder", false, false).unwrap());
            let folders = destination_is_folder(root.to_str(), &cwd, "folder", false).unwrap();
            assert_eq!(folders, vec![target("src/folder", &None)]);
            let missing = format!("{}/src/missing", cd_root.display());
            assert_eq!(
                logical_cwd(root.to_str().unwrap(), Some(&missing)).unwrap(),
                Some("src/missing".into())
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unplaced_logical_cd_never_loses_its_candidate_silently() {
        let mut input = serde_json::json!({"fixture": {
            "dirs": ["repo/src/a/b"],
            "symlinks": [{"path": "entry", "target": "repo"}]
        }});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let cwd = format!(
            "{}/entry/..",
            fixture.path.canonicalize().unwrap().display()
        );
        assert!(matches!(
            logical_cwd(root.to_str().unwrap(), Some(&cwd)),
            Err(ReadError::LogicalDirectory(_))
        ));
        let ctx = crate::decide::StepContext {
            harness: "opencode".into(),
            root: root.to_str().unwrap().into(),
            step: "build".into(),
            may_write: vec!["src/**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        let result = crate::decide::decide(
            &ctx,
            "bash",
            &serde_json::json!({"command": format!("cd '{cwd}' && cp -P a/b/up up")}),
        );
        match result {
            crate::decide::Decision::Deny { reason, next } => {
                assert!(reason.contains("logical cd folder"), "{reason}");
                assert!(
                    !reason.to_ascii_lowercase().contains("spell the cd folder"),
                    "{reason}"
                );
                assert!(
                    next.contains("Spell the cd folder from the repository root."),
                    "{next}"
                );
            }
            _ => panic!("must deny unplaced logical folder: {result:?}"),
        }
        let result = crate::decide::decide(
            &ctx,
            "bash",
            &serde_json::json!({"command": format!(
                "cd '{cwd}' && cp -r '{}/src/a' '{}/src/new'", ctx.root, ctx.root
            )}),
        );
        assert_eq!(result, crate::decide::Decision::Allow);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_restore_places_are_not_reported_as_link_commands() {
        let mut input = serde_json::json!({"fixture": {
            "dirs": ["repo/src"],
            "symlinks": [{"path": "repo/src/loop", "target": "loop"}]
        }});
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let ctx = crate::decide::StepContext {
            harness: "opencode".into(),
            root: root.to_str().unwrap().into(),
            step: "build".into(),
            may_write: vec!["src/**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in ["git restore src/loop/file", "git checkout -- src/loop/file"] {
            let result =
                crate::decide::decide(&ctx, "bash", &serde_json::json!({"command": command}));
            match result {
                crate::decide::Decision::Deny { reason, next } => {
                    assert!(reason.contains("Cannot resolve"), "{reason}");
                    assert!(!reason.contains("link command"), "{reason}");
                    assert!(next.contains("fix the symlink"), "{next}");
                }
                _ => panic!("must deny {command}: {result:?}"),
            }
        }
    }

    #[test]
    fn uncovered_root_restore_glob_names_the_repository_root() {
        let ctx = crate::decide::StepContext {
            harness: "opencode".into(),
            root: "/work/repo".into(),
            step: "build".into(),
            may_write: vec!["*.rs".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        let result = crate::decide::decide(
            &ctx,
            "bash",
            &serde_json::json!({"command": "git restore '*.rs'"}),
        );
        match result {
            crate::decide::Decision::Deny { reason, .. } => {
                assert!(reason.contains("the repository root"), "{reason}");
                assert!(!reason.contains("``"), "{reason}");
            }
            _ => panic!("must deny root restore: {result:?}"),
        }
    }

    #[test]
    fn restore_globs_require_coverage_for_literal_folder_descendants_too() {
        for (pathspec, may_write, allowed) in [
            ("src/*.rs", "src/**/*.rs", false),
            ("src/**.rs", "src/**/*.rs", false),
            ("src/**/*.rs", "src/**/*.rs", false),
            ("*.rs", "**/*.rs", false),
            ("src/*.rs", "src/**", true),
            ("*.rs", "**", true),
            ("src/*.rs", "src/*.rs", false),
            ("src/*.rs", "src/**/*.txt", false),
            ("src/*.rs", "other/**/*.rs", false),
            ("src/a*.rs", "src/**/*.rs", false),
            ("src/*/a.rs", "src/**/*.rs", false),
            ("src/**/a*.rs", "src/**/*.rs", false),
            ("src/*?.rs", "src/**/*.rs", false),
        ] {
            let ctx = crate::decide::StepContext {
                harness: "opencode".into(),
                root: "/work/repo".into(),
                step: "build".into(),
                may_write: vec![may_write.into()],
                frozen: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            let result = crate::decide::decide(
                &ctx,
                "bash",
                &serde_json::json!({"command": format!("git restore '{pathspec}'")}),
            );
            assert_eq!(
                result == crate::decide::Decision::Allow,
                allowed,
                "{pathspec}, {may_write}: {result:?}"
            );
        }
    }

    #[test]
    fn mklink_backslashes_put_symbolic_targets_beside_the_link() {
        let line = read(r#"mklink /D "src\l" "..\docs""#, None).unwrap();
        let place = &line.commands[0].links[0].places[0];
        assert_eq!(place.path, target("src/l", &None));
        assert_eq!(place.target, target("../docs", &Some("src".into())));
        let line = read(r#"mklink /J "src\l" "..\docs""#, None).unwrap();
        assert_eq!(
            line.commands[0].links[0].places[0].target,
            target("../docs", &None)
        );
    }

    #[test]
    fn restore_glob_places_require_full_subtree_coverage() {
        for command in ["git restore 'src/*.rs'", "git checkout main -- 'src/*.rs'"] {
            let line = read(command, Some("work")).unwrap();
            assert_eq!(
                line.commands[0].restored,
                vec![target("src", &Some("work".into()))]
            );
            let ctx = crate::decide::StepContext {
                harness: "opencode".into(),
                root: "/work/repo".into(),
                step: "build".into(),
                may_write: vec!["src/*.rs".into()],
                frozen: vec![],
                harness_owned: vec![],
                scratchpad: None,
            };
            let result =
                crate::decide::decide(&ctx, "bash", &serde_json::json!({"command": command}));
            match result {
                crate::decide::Decision::Deny { reason, next } => {
                    assert!(reason.contains("outside step"), "{reason}");
                    assert!(next.contains("restore single paths"), "{next}");
                }
                _ => panic!("must deny {command}: {result:?}"),
            }
        }
    }

    #[test]
    fn recursive_removal_places_keep_options_and_git_pathspecs() {
        for command in [
            "rm -r tests",
            "rm -rf tests",
            "rm -fR tests",
            "rm --rec tests",
            "rm tests -r",
            "git rm -r tests",
            "git rm 'tests/*'",
        ] {
            let line = read(command, Some("src")).unwrap();
            assert_eq!(
                line.commands[0].removed,
                vec![target("tests", &Some("src".into()))],
                "{command}"
            );
        }
        let line = read("cd src && git rm -r ':/'", None).unwrap();
        assert_eq!(line.commands[1].removed, vec![target(".", &None)]);
        for command in ["rm -d tests", "rm -f tests", "rm -- -r", "git rm tests"] {
            assert!(
                read(command, None).unwrap().commands[0].removed.is_empty(),
                "{command}"
            );
        }
    }

    fn transfer(command: &str) -> TransferOperands {
        let commands = split_commands(tokenise(command).unwrap()).unwrap();
        let words = &commands[0].words;
        transfer_operands(words, &program_targets(words, None).unwrap())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn transfer_options_choose_whether_links_are_kept() {
        for (options, expected) in [
            ("", false),
            ("-P", true),
            ("-d", true),
            ("-a", true),
            ("-R", true),
            ("-r", true),
            ("-H", true),
            ("-l", true),
            ("--link", true),
            ("-lP", true),
            ("-lR", true),
            ("-lL", true),
            ("-lRL", true),
            ("-lPL", true),
            ("-lH", true),
            ("-Ll", true),
            ("--link --dereference", true),
            ("--dereference --link", true),
            ("--link --no-dereference", true),
            ("--no-dereference", true),
            ("--archive", true),
            ("--recursive", true),
            ("-RL", false),
            ("-PL", false),
            ("-LP", true),
            ("-LH", true),
            ("-HL", false),
            ("-L -R", false),
            ("-L -a", true),
            ("-a --dereference", false),
            ("--dereference --no-dereference", true),
            ("--mystery -L", true),
            ("-S L", false),
        ] {
            assert_eq!(
                transfer(&format!("cp {options} a b")).keeps_links,
                expected,
                "{options}"
            );
        }
        for command in ["mv a b", "git mv a b", "mv --mystery a b"] {
            assert!(transfer(command).keeps_links, "{command}");
        }
        assert!(!transfer("install a b").keeps_links);
    }

    #[test]
    fn transfer_places_include_file_and_folder_forms() {
        for (command, expected) in [
            ("cp -P a b", vec!["b", "b/a"]),
            ("cp -P a dir/", vec!["dir/a"]),
            ("cp -Pt dir a", vec!["dir/a"]),
            ("mv --target-directory=dir a", vec!["dir/a"]),
            ("cp -PT a b", vec!["b"]),
            ("cp -P a other dir", vec!["dir/a"]),
        ] {
            assert_eq!(transfer(command).places("a"), expected, "{command}");
        }
    }

    #[test]
    fn restored_places_keep_cd_and_pathspec_folders() {
        let line = read("cd src && git restore t 'deep/*/a.rs'", None).unwrap();
        assert_eq!(
            line.commands[1].restored,
            vec![
                target("t", &Some("src".into())),
                target("deep", &Some("src".into()))
            ]
        );
        assert!(!line.commands[1].restores_worktree);
    }

    #[test]
    fn checkout_branch_forms_record_the_whole_worktree_not_the_cwd() {
        for command in [
            "git checkout -b x main",
            "git checkout -B x main",
            "git checkout --orphan x main",
            "git checkout --detach R",
            "git checkout main",
            "git restore ':top:src/a.rs'",
        ] {
            let line = read(&format!("cd src && {command}"), None).unwrap();
            assert!(line.commands[1].restores_worktree, "{command}");
        }
        let line = read("git checkout -b x", None).unwrap();
        assert!(line.targets().is_empty());
        assert!(line.commands[0].restored.is_empty());
        assert!(!line.commands[0].restores_worktree);
        let line = read("git checkout main", None).unwrap();
        assert_eq!(line.commands[0].restored, vec![target("main", &None)]);
        let line = read("git checkout R -- a", None).unwrap();
        assert_eq!(line.commands[0].restored, vec![target("a", &None)]);
        assert!(!line.commands[0].restores_worktree);
    }

    #[test]
    fn checkout_without_pathspecs_covers_the_worktree_unless_only_creating_a_branch() {
        for command in [
            "git checkout",
            "git checkout -f",
            "git checkout --force",
            "git checkout -f --",
            "git checkout -fq",
            "git checkout main --",
            "git checkout -f main --",
            "git checkout --no-overlay main --",
        ] {
            let line = read(command, Some("src")).unwrap();
            assert!(line.commands[0].restores_worktree, "{command}");
            assert!(line.commands[0].restored.is_empty(), "{command}");
        }
        for command in [
            "git checkout -b feat",
            "git checkout -B feat",
            "git checkout --orphan feat",
            "git checkout --detach",
        ] {
            let line = read(command, Some("src")).unwrap();
            assert!(!line.commands[0].restores_worktree, "{command}");
        }
    }

    #[test]
    fn forced_branch_only_checkouts_restore_the_whole_worktree() {
        for args in [
            "-f -b feat",
            "-fb feat",
            "-bfeat -f",
            "--force -b feat",
            "--for --det",
            "-f --detach",
            "-fd",
            "-f --orphan z",
            "-B x -f",
            "-b feat -f --",
        ] {
            let command = format!("cd src && git checkout {args}");
            let line = read(&command, None).unwrap();
            assert!(line.commands[1].restores_worktree, "{command}");
            assert!(line.commands[1].restored.is_empty(), "{command}");
        }
    }

    #[test]
    fn branch_option_values_and_negated_force_do_not_force_checkout() {
        for args in [
            "-b y1",
            "-m -b y1",
            "-bfeat",
            "-bf",
            "-Bf",
            "--orphan f",
            "--no-force -b y1",
            "-f --no-force -b y1",
            "--no-for --det",
        ] {
            let command = format!("git checkout {args}");
            let line = read(&command, Some("src")).unwrap();
            assert!(!line.commands[0].restores_worktree, "{command}");
        }
    }

    #[test]
    fn pathless_restore_only_covers_the_worktree_in_patch_mode() {
        for args in ["-p", "--patch", "--patc -s main", "-qp", "-p --"] {
            let command = format!("cd src && git restore {args}");
            let line = read(&command, None).unwrap();
            assert!(line.commands[1].restores_worktree, "{command}");
            assert!(line.commands[1].restored.is_empty(), "{command}");
        }
        for args in [
            "",
            "--worktree",
            "--no-patch",
            "-p --no-patch",
            "-s patch",
            "-sp",
        ] {
            let command = format!("git restore {args}");
            let line = read(&command, Some("src")).unwrap();
            assert!(!line.commands[0].restores_worktree, "{command}");
        }
        let line = read("git restore -p src/a.rs", None).unwrap();
        assert!(!line.commands[0].restores_worktree);
        assert_eq!(line.commands[0].restored, vec![target("src/a.rs", &None)]);
    }

    #[test]
    fn backslash_pathspec_places_start_before_the_escape() {
        for (command, place) in [
            (r"git restore -s main 'src\/t'", "."),
            (r"git checkout main 'sr\c/t'", "."),
            (r"git checkout main -- 'sr\c/t'", "."),
            (r"git restore 'src/t\?/a.rs'", "src"),
        ] {
            let line = read(command, Some("src")).unwrap();
            assert!(
                line.commands[0]
                    .restored
                    .contains(&target(place, &Some("src".into()))),
                "{command}: {:?}",
                line.commands[0].restored
            );
        }
    }

    #[test]
    fn shell_records_carried_operands_without_disk_access_on_all_hosts() {
        let line = read("cp -P a b", Some("src")).unwrap();
        let carried = &line.commands[0].carried;
        assert_eq!(carried.len(), 1);
        assert_eq!(carried[0].source, target("a", &Some("src".into())));
        assert_eq!(
            carried[0].places,
            vec![
                target("b", &Some("src".into())),
                target("b/a", &Some("src".into()))
            ]
        );
    }

    #[test]
    fn hard_link_copies_record_carried_operands_without_disk_access() {
        for command in ["cp -l a b", "cp --link a b", "cp -lP a b", "cp -lR a b"] {
            let line = read(command, Some("src")).unwrap();
            let carried = &line.commands[0].carried;
            assert_eq!(carried.len(), 1, "{command}");
            assert_eq!(carried[0].source, target("a", &Some("src".into())));
            assert_eq!(
                carried[0].places,
                vec![
                    target("b", &Some("src".into())),
                    target("b/a", &Some("src".into()))
                ]
            );
        }
        assert_eq!(
            read("cp -lL a b", None).unwrap().commands[0].carried.len(),
            1
        );
    }

    #[test]
    fn ln_hard_links_record_carried_operands_without_disk_access() {
        for (command, expected) in [
            ("ln a b", vec!["b", "b/a"]),
            ("ln -P a b", vec!["b", "b/a"]),
            ("ln -L a b", vec!["b", "b/a"]),
            ("ln --physical a b", vec!["b", "b/a"]),
            ("ln --logical a b", vec!["b", "b/a"]),
            ("link a b", vec!["b"]),
            ("mklink /H b a", vec!["b"]),
            ("ln -t d a", vec!["d/a"]),
            ("ln a d/", vec!["d/a"]),
            ("ln -T a b", vec!["b"]),
        ] {
            let cwd = Some("src".into());
            let line = read(command, cwd.as_deref()).unwrap();
            let carried = &line.commands[0].carried;
            assert_eq!(carried.len(), 1, "{command}");
            assert_eq!(carried[0].source, target("a", &cwd), "{command}");
            assert_eq!(
                carried[0].places,
                expected
                    .iter()
                    .map(|raw| target(raw, &cwd))
                    .collect::<Vec<_>>(),
                "{command}"
            );
        }
        let line = read("ln a other d/", None).unwrap();
        assert_eq!(line.commands[0].carried.len(), 2);
        for (carried, source) in line.commands[0].carried.iter().zip(["a", "other"]) {
            assert_eq!(carried.source, target(source, &None));
            assert_eq!(carried.places, vec![target(&format!("d/{source}"), &None)]);
        }
        for command in ["ln -s a b", "mklink /J b a"] {
            assert!(
                read(command, None).unwrap().commands[0].carried.is_empty(),
                "{command}"
            );
        }
    }

    #[test]
    fn parents_places_keep_the_source_path_instead_of_its_basename() {
        for source in ["src/a/up", "./src/a/up", "././src/a/up"] {
            let command = format!("cp --parents -P {source} src/z");
            assert_eq!(
                transfer(&command).places(source),
                vec!["src/z/src/a/up"],
                "{command}"
            );
        }
    }

    #[test]
    fn recursive_transfers_record_subtrees_without_reading_disk() {
        for (command, expected) in [
            ("cp -r src/a/. tests/unit/", vec!["tests/unit"]),
            ("cp -r src/a/. tests/unit", vec!["tests/unit"]),
            ("cp -rT src/a tests/unit/", vec!["tests/unit"]),
            ("cp -rT src/a tests/unit", vec!["tests/unit"]),
            ("cp -rt tests/unit src/a/.", vec!["tests/unit"]),
            (
                "cp -R -t tests/unit src/a/",
                vec!["tests/unit/a", "tests/unit"],
            ),
            ("cp src/a/. -r tests/unit", vec!["tests/unit"]),
            ("cp -r -- src/a/. tests/unit", vec!["tests/unit"]),
            (
                "cp -r src/b src/a/. tests/unit/",
                vec!["tests/unit/b", "tests/unit"],
            ),
            ("cp -a src/a/. tests/unit", vec!["tests/unit"]),
            (
                "cp --archive src/a tests/unit",
                vec!["tests/unit", "tests/unit/a"],
            ),
            (
                "cp --recursive src/a tests/unit/",
                vec!["tests/unit", "tests/unit/a"],
            ),
            ("cp -rl src/a/. tests/unit", vec!["tests/unit"]),
            ("cp -rs src/a/. tests/unit", vec!["tests/unit"]),
            ("cp -rlT src/a tests/unit/", vec!["tests/unit"]),
            ("cp -rl -t tests/unit src/a/.", vec!["tests/unit"]),
            (
                "cp -r --parents ./src/a/. tests/unit",
                vec!["tests/unit/src/a"],
            ),
            (
                "cp -r src/a src/b tests/unit",
                vec!["tests/unit/a", "tests/unit/b"],
            ),
            ("cp -rt tests/unit src/a/..", vec!["tests"]),
            ("mv -T src/a tests/unit", vec!["tests/unit", "src/a"]),
            ("mv src/a src/b", vec!["src/b", "src/b/a", "src/a"]),
            ("git mv src/a src/b", vec!["src/b", "src/b/a", "src/a"]),
            (
                "mv src/a src/b tests/unit/",
                vec!["tests/unit/a", "tests/unit/b", "src/a", "src/b"],
            ),
            ("cp --mystery src/a tests/unit", vec!["src/a", "tests/unit"]),
            (
                "mv --mystery=tests/unit src/a src/b",
                vec!["src/a", "src/b", "tests/unit"],
            ),
            ("cp src/a src/b", vec![]),
            ("cp -P src/a src/b", vec![]),
            ("cp -l src/a src/b", vec![]),
            ("install src/a src/b", vec![]),
            ("install --mystery src/a src/b", vec![]),
        ] {
            let line = read(command, None).unwrap_or_else(|why| panic!("{command}: {why}"));
            // Text normalisation is host-independent and does not read disk.
            let mut actual = Vec::new();
            for path in &line.commands[0].subtrees {
                let path =
                    crate::normalise::normalise("/repo", path.cwd.as_deref(), &path.raw).unwrap();
                if !actual.contains(&path) {
                    actual.push(path);
                }
            }
            assert_eq!(actual, expected, "{command}");
        }
    }

    #[test]
    fn subtree_targets_keep_working_directories_but_stay_out_of_public_targets() {
        let line = read("cd src && cp -r a b", None).unwrap();
        assert_eq!(
            line.targets(),
            vec![
                target("a", &Some("src".into())),
                target("b", &Some("src".into()))
            ]
        );
        assert_eq!(
            line.commands[1].subtrees,
            vec![
                target("b", &Some("src".into())),
                target("b/a", &Some("src".into()))
            ]
        );
        let line = read("cd src; cp -r a b", None).unwrap();
        assert_eq!(line.commands[1].subtrees.len(), 4);
    }

    #[test]
    fn no_directory_accepts_one_source_with_a_slash_destination_only() {
        assert!(!transfer("cp -rT src/a tests/unit/").folder);
        for command in [
            "cp -rT src/a src/b tests/unit/",
            "cp -rT -t tests/unit src/a",
        ] {
            assert!(read(command, None).is_err(), "{command}");
        }
    }

    #[test]
    fn real_file_transfers_have_plain_destinations_and_no_subtrees() {
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src/a", "repo/src/b", "repo/src/folder.rs"],
                "files": ["repo/src/file.rs", "repo/src/a/x"]
            }
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        for (command, source, destination) in [
            ("mv src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("git mv src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("cp -r src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("mv src/file.rs src/b/", "src/file.rs", "src/b/file.rs"),
            ("mv -t src/b src/file.rs", "src/file.rs", "src/b/file.rs"),
            ("mv -T src/file.rs src/new.rs", "src/file.rs", "src/new.rs"),
            ("mv src/a/x src/b/y", "src/a/x", "src/b/y"),
            ("mv src/missing src/new.rs", "src/missing", "src/new.rs"),
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            assert!(
                line.commands[0].subtrees.is_empty(),
                "{command}: {:?}",
                line.commands[0]
            );
            assert_eq!(
                line.commands[0].targets,
                vec![target(source, &None), target(destination, &None)],
                "{command}"
            );
        }
        for command in [
            "mv src/a src/c",
            "mv src/folder.rs src/new.rs",
            "mv src/missing/ src/new.rs",
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            assert!(!line.commands[0].subtrees.is_empty(), "{command}");
        }
        let line = read_checked("mv file.rs new.rs", Some("src"), Some(root)).unwrap();
        assert!(line.commands[0].subtrees.is_empty());
        assert!(
            line.commands[0]
                .targets
                .iter()
                .all(|path| path.cwd.as_deref() == Some("src"))
        );
    }

    #[test]
    fn plain_file_copies_check_the_entry_inside_a_destination_folder() {
        let mut input = serde_json::json!({
            "fixture": {
                "dirs": ["repo/src/b"],
                "files": ["repo/src/file.rs", "repo/src/existing.rs"]
            }
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        for (command, destinations) in [
            ("cp src/file.rs src/b", vec!["src/b", "src/b/file.rs"]),
            ("cp src/file.rs src/new.rs", vec!["src/new.rs"]),
            ("cp src/file.rs src/existing.rs", vec!["src/existing.rs"]),
            ("cp -T src/file.rs src/b", vec!["src/b"]),
            ("cp --no-target-directory src/file.rs src/b", vec!["src/b"]),
            (
                "mkdir -p src/m && cp src/file.rs src/m",
                vec!["src/m", "src/m/file.rs"],
            ),
            (
                "true && cp src/file.rs src/existing.rs",
                vec!["src/existing.rs"],
            ),
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            let writes = line.commands.last().unwrap();
            let mut actual = writes.targets.clone();
            actual.dedup();
            let expected: Vec<_> = std::iter::once("src/file.rs")
                .chain(destinations)
                .map(|raw| target(raw, &None))
                .collect();
            assert_eq!(actual, expected, "{command}");
            assert!(writes.subtrees.is_empty(), "{command}");
        }
    }

    #[test]
    fn plain_file_copies_without_a_real_root_keep_plain_targets() {
        for root in [None, Some("/missing-copy-repository")] {
            for command in ["cp a b", "true && cp a b"] {
                let line = read_checked(command, None, root).unwrap();
                assert_eq!(
                    line.commands.last().unwrap().targets,
                    vec![target("a", &None), target("b", &None)],
                    "{command}: {root:?}"
                );
            }
        }
    }

    #[test]
    fn target_folder_options_after_a_source_keep_conservative_operands() {
        for program in ["cp", "mv"] {
            for option in [
                "-T",
                "-fT",
                "--no-target-directory",
                "--no-target-dir",
                "-t tests/x",
                "-fttests/x",
                "--target-directory=tests/x",
                "--target-dir=tests/x",
            ] {
                let command = format!("{program} src/a/fee_test.rs {option} tests/unit");
                let transfer = transfer(&command);
                assert!(transfer.destination.is_empty(), "{command}");
                assert!(
                    transfer.sources.iter().any(|path| path == "tests/unit"),
                    "{command}"
                );
                assert!(transfer.recursive, "{command}");
            }
        }
    }

    #[test]
    fn target_folder_letters_in_option_values_do_not_make_transfers_uncertain() {
        for command in [
            "cp -ST src/a/other.rs tests/unit",
            "cp -St src/a/other.rs tests/unit",
            "cp -S -T src/a/other.rs tests/unit",
            "cp --suffix=-T src/a/other.rs tests/unit",
            "cp --suffix -t src/a/other.rs tests/unit",
            "mv -ST src/a/other.rs tests/unit",
            "git mv src/a/other.rs -f tests/unit",
        ] {
            assert_eq!(transfer(command).destination, "tests/unit", "{command}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_copy_destination_does_not_claim_to_be_a_link_command() {
        use std::os::unix::fs::PermissionsExt;
        struct RestorePermissions(std::path::PathBuf, std::fs::Permissions);
        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
            }
        }
        if adlc_conformance::test_env::skip_when_permissions_are_ignored(
            "an_unreadable_copy_destination_does_not_claim_to_be_a_link_command",
        ) {
            return;
        }
        let mut input = serde_json::json!({
            "id": "unreadable-copy-destination",
            "fixture": {
                "dirs": ["repo/src/a", "repo/tests/locked/unit"],
                "files": ["repo/src/a/fee_test.rs"]
            },
            "context": {
                "harness": "opencode", "step": "build", "root": "",
                "mayWrite": ["src/**", "tests/**"],
                "frozen": [], "harnessOwned": []
            },
            "request": {"tool": "bash", "args": {
                "command": "cp src/a/fee_test.rs tests/locked/unit"
            }}
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        input["context"]["root"] = serde_json::json!(root.to_str().unwrap());
        let locked = root.join("tests/locked");
        let permissions = std::fs::metadata(&locked).unwrap().permissions();
        let _restore = RestorePermissions(locked.clone(), permissions);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let reply = crate::conformance::tool_before_reply(&input);
        assert_eq!(reply["decision"], "deny", "{reply}");
        let reason = reply["reason"].as_str().unwrap();
        assert!(reason.contains("tests/locked"), "{reply}");
        assert!(!reason.contains("link command"), "{reply}");
        assert!(!reply["next"].as_str().unwrap().is_empty(), "{reply}");
    }

    #[test]
    fn late_dash_words_are_possible_transfer_operands() {
        for program in ["cp", "mv"] {
            for word in ["-T", "-v", "-f", "--no-target-directory", "--", "-ST"] {
                let command = format!("{program} src/a/other.rs src/a/fee_test.rs {word}");
                let transfer = transfer(&command);
                assert_eq!(
                    transfer.bsd_operands,
                    vec!["src/a/other.rs", "src/a/fee_test.rs", word],
                    "{command}"
                );
                let line = read(&command, None).unwrap();
                assert!(
                    line.commands[0].sources.iter().any(|path| path.raw == word),
                    "{command}"
                );
                assert!(
                    line.commands[0]
                        .bsd_subtrees
                        .iter()
                        .any(|path| path.raw == word),
                    "{command}"
                );
            }
        }
        for command in [
            "cp src/a/other.rs -S -T tests/unit",
            "cp src/a/other.rs --suffix -T tests/unit",
            "cp -S -T src/a/other.rs -v",
        ] {
            let transfer = transfer(command);
            let operand = if command.ends_with("-v") { "-v" } else { "-T" };
            assert!(
                transfer.bsd_operands.iter().any(|path| path == operand),
                "{command}"
            );
            if command.starts_with("cp -S") {
                assert!(
                    !transfer.bsd_operands.iter().any(|path| path == "-T"),
                    "{command}"
                );
            }
        }
    }

    #[test]
    fn only_missing_sources_need_conservative_checks_after_an_earlier_command() {
        let mut input = serde_json::json!({
            "fixture": {"dirs": ["repo/src"], "files": ["repo/src/file.rs"]}
        });
        let fixture = adlc_conformance::fixture::materialise_paths(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"),
            &mut input,
        )
        .unwrap()
        .unwrap();
        let root = fixture.path.canonicalize().unwrap().join("repo");
        let root = root.to_str().unwrap();
        for (command, has_subtrees) in [
            ("mv src/missing src/new", false),
            ("true && mv src/missing src/new", true),
            ("true; cp -r src/missing src/new", true),
            ("true && mv src/file.rs src/new.rs", false),
            ("true; cp -r src/file.rs src/new.rs", false),
        ] {
            let line = read_checked(command, None, Some(root)).unwrap();
            assert_eq!(
                !line.commands.last().unwrap().subtrees.is_empty(),
                has_subtrees,
                "{command}"
            );
        }
    }
}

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
            && !root
                .join(dir.as_deref().unwrap_or(""))
                .join(folder)
                .is_dir()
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

/// Programs that only read.
pub(crate) const READ_ONLY: &[&str] = &[
    "cat", "grep", "ls", "head", "tail", "wc", "echo", "printf", "pwd", "true", "test", "[",
    "diff", "cut",
];

/// Programs that only read in some forms: [`reads_only`] checks their arguments.
pub(crate) const READ_ONLY_FORMS: &[&str] = &["date", "sed", "awk", "jq", "python3", "python"];

/// Whether a program from [`READ_ONLY`] or [`READ_ONLY_FORMS`] only reads with these literal arguments.
pub(crate) fn reads_only(program: &str, args: &[&str]) -> bool {
    match program {
        "date" => date_reads(args),
        "sed" => sed_prints(args),
        "awk" => awk_reads(args),
        "jq" => jq_reads(args),
        "python3" | "python" => json_tool(args) == Some(JsonTool::Isolated),
        _ => READ_ONLY.contains(&program),
    }
}

/// Whether `printf` may assign a shell variable: `printf -v NAME` sets a variable, such as
/// `HOME` or `CDPATH`, without `=` or `$`. A first argument that is not literal, or that
/// starts with `-` and is not `--`, may be such an option.
fn printf_may_assign(args: &[Word]) -> bool {
    args.first().is_some_and(|first| {
        first
            .literal()
            .map_or(true, |text| text.starts_with('-') && text != "--")
    })
}

/// `jq` that only prints: a filter, input files and options from a fixed list. `-i`,
/// `--in-place` (an edit in place in some jq versions) and every other option stay unknown.
/// A file may not start with `-`.
fn jq_reads(args: &[&str]) -> bool {
    jq_operands(args).is_some_and(|operands| operands > 0)
}

/// The number of operands of a `jq` call with only read-form options: the filter and the
/// input files. `None` when an option is not a read-form option.
fn jq_operands(args: &[&str]) -> Option<usize> {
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
            | "--ascii-output"
            | "--tab" => true,
            option if option.starts_with('-') => {
                let flags = &option[1..];
                !flags.is_empty() && flags.chars().all(|c| "rjcesnRSMa".contains(c))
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
fn grep_stdin(args: &[&str]) -> bool {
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
fn date_reads(args: &[&str]) -> bool {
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

/// `sed -n 'LINESp' FILE…`: print a line or a range of lines. `LINES` is `N`, `$`, `N,M` or `N,$`. Every
/// other script can write or run a program (`w`, `e`, `s///w`), so it stays unknown.
fn sed_prints(args: &[&str]) -> bool {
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
fn awk_reads(args: &[&str]) -> bool {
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
fn awk_assignment(text: &str) -> bool {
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
fn awk_program_reads(program: &str) -> bool {
    let after_action = program.find('{').map_or("", |at| &program[at..]);
    !program.trim().is_empty()
        && !program.contains(['\0', '@'])
        && !program.contains("system")
        && !program.contains("getline")
        && !program.contains("extension")
        && !program.replace("||", "").contains('|')
        && !after_action.contains('>')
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

/// Git commands that only read.
const GIT_READ_ONLY: &[&str] = &[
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
];

#[cfg(test)]
mod gh_tests {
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
    fn timeout_prefixes_are_literal_and_wrap_a_known_program() {
        let len = |command: &str| {
            let words = tokenise(command)
                .and_then(split_commands)
                .unwrap()
                .remove(0)
                .words;
            timeout_prefix_len(&words)
        };
        for (command, words) in [
            ("timeout 5 ls", 2),
            ("timeout 1.5 cargo test", 2),
            ("timeout 10m git status", 2),
            ("timeout -k5 -sKILL 2h npm test", 4),
            ("timeout --kill-after=3 --signal=TERM 600 pytest", 4),
            ("timeout --preserve-status --foreground -v 5 go test", 5),
            ("timeout -s TERM -k 5 -- 9 cat a", 7),
        ] {
            assert_eq!(len(command), Some(words), "{command}");
        }
        for command in [
            "timeout ls",
            "timeout 5",
            "timeout $T ls",
            "timeout 5. ls",
            "timeout 5x ls",
            "timeout 1e3 ls",
            "timeout --bogus 5 ls",
            "timeout -s 'A B' 5 ls",
            "timeout -k $K 5 ls",
            "timeout 5 -v ls",
            "timeout 5 cd src",
            "timeout 5 cp a b",
            "timeout 5 ln -s a b",
            "timeout 5 sh -c ls",
            "timeout 5 ./script",
            "timeout 5 /usr/bin/git status",
            "timeout 5 make",
            "env timeout 5 ls",
            "'timeout' 5 $X",
        ] {
            assert_eq!(len(command), None, "{command}");
        }
    }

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

    #[test]
    fn pull_request_commands_have_no_local_targets() {
        for command in ["view", "list", "status", "diff", "checks"] {
            let shell = format!("gh pr {command}");
            assert_eq!(
                targets(&shell, None),
                ShellTargets::Known(vec![]),
                "{shell}"
            );
        }
    }

    #[test]
    fn other_gh_commands_have_unknown_writes() {
        for shell in [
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
        ] {
            assert!(
                matches!(targets(shell, None), ShellTargets::Unknown { .. }),
                "{shell}"
            );
        }
    }

    #[test]
    fn issue_reads_have_no_local_targets() {
        for shell in [
            "gh issue view 7 --comments",
            "gh issue list --state open",
            "gh issue status",
        ] {
            assert_eq!(targets(shell, None), ShellTargets::Known(vec![]), "{shell}");
        }
        assert!(
            matches!(targets("gh issue view 7 > x.md", None), ShellTargets::Known(paths) if !paths.is_empty())
        );
    }

    #[test]
    fn issue_writes_and_browser_flags_have_unknown_writes() {
        for shell in [
            "gh issue",
            "gh issue create --title T",
            "gh issue comment 7 --body x",
            "gh issue close 7",
            "gh issue edit 7 --body x",
            "gh issue develop 7",
            "gh issue view 7 --web",
            "gh issue view 7 -w",
            "gh issue $ACTION 7",
            "PAGER=custom gh issue view 7",
            "gh --repo x/y issue view 7",
            "gh issues view 7",
        ] {
            assert!(
                matches!(targets(shell, None), ShellTargets::Unknown { .. }),
                "{shell}"
            );
        }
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
    }

    #[test]
    fn gh_after_an_earlier_assignment_on_the_line_is_unknown() {
        for shell in [
            "PAGER=custom; gh pr view 7",
            "PAGER=custom && gh pr view 7",
            "export PAGER=custom; gh pr view 7",
            "declare -x GH_REPO=other/repo; gh pr status",
            "read GH_PAGER < /dev/null; gh issue view 7",
        ] {
            assert!(
                matches!(targets(shell, None), ShellTargets::Unknown { .. }),
                "{shell}"
            );
        }
        assert!(matches!(
            step_targets(
                "GH_REPO=other/repo; gh pr create --head change --body Description",
                None
            ),
            ShellTargets::Unknown { .. }
        ));
        assert_eq!(
            targets("gh pr view 7; PAGER=custom; true", None),
            ShellTargets::Known(vec![])
        );
    }

    #[test]
    fn pull_request_redirects_still_have_local_targets() {
        assert!(
            matches!(targets("gh pr view 7 > x.md", None), ShellTargets::Known(paths) if !paths.is_empty())
        );
        assert!(matches!(
            targets("gh pr view 7 && gh pr merge 7", None),
            ShellTargets::Unknown { .. }
        ));
    }

    #[test]
    fn gh_api_reads_of_one_issue_or_pull_request_have_no_writes() {
        for shell in [
            "gh api repos/o/r/issues/7",
            "gh api repos/o/r/pulls/7",
            "gh api repos/o/r/issues/7/comments",
            "gh api repos/o/r/pulls/7/comments",
            "gh api /repos/o/r/issues/7",
            "gh api 'repos/{owner}/{repo}/issues/7'",
            "gh api repos/my-org/my.repo_2/pulls/12",
            "gh api -X GET repos/o/r/issues/7",
            "gh api --method GET repos/o/r/issues/7",
            "gh api --method=GET repos/o/r/issues/7",
            "gh api repos/o/r/issues/7/comments --paginate",
            "gh api repos/o/r/issues/7 --jq .title",
            "gh api repos/o/r/issues/7 -q '.title,.body'",
            "gh api repos/o/r/issues/7 --jq='.[].body'",
            "gh api -H 'Accept: application/vnd.github.raw+json' repos/o/r/issues/7",
            "gh api --header='accept: application/json' repos/o/r/pulls/7",
        ] {
            assert_eq!(targets(shell, None), ShellTargets::Known(vec![]), "{shell}");
        }
        assert!(
            matches!(targets("gh api repos/o/r/issues/7 > x.json", None), ShellTargets::Known(paths) if !paths.is_empty())
        );
    }

    #[test]
    fn other_gh_api_forms_have_unknown_writes() {
        for shell in [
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
            "gh api repos/o/r/issues",
            "gh api repos/o/r/issues/7/labels",
            "gh api repos/o/r/issues/7/comments/9",
            "gh api repos/o/r/issues/comments/9",
            "gh api repos/o/r/pulls/7/merge",
            "gh api repos/o/r/pulls/7/reviews",
            "gh api repos/o/r/issues/x",
            "gh api repos/o/r/issues/",
            "gh api repos/o/r/issues/7/",
            "gh api repos/o/r/issues/7?state=all",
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
            "gh api repos/o/r",
            "gh api 'repos/{owner}/{other}/issues/7'",
            "gh api repos/$OWNER/r/issues/7",
            "gh api repos/o/r/issues/$N",
            "gh api repos/o/r/issues/7 --jq $FILTER",
            "gh api repos/o/r/issues/7 --jq",
            "GH_HOST=example.com gh api repos/o/r/issues/7",
            "gh api repos/o/r/issues/7 --web",
        ] {
            assert!(
                matches!(targets(shell, None), ShellTargets::Unknown { .. }),
                "{shell}"
            );
        }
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
            | "cargo"
            | "npm"
            | "pnpm"
            | "yarn"
            | "go"
            | "pytest"
            | "adlc-next"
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
        "adlc-next" if adlc_help_or_version(args) => Ok(Vec::new()),
        read_only if READ_ONLY.contains(&read_only) => Ok(Vec::new()),
        "date" if literal_texts(args).is_some_and(|texts| date_reads(&texts)) => Ok(Vec::new()),
        "awk" if literal_texts(args).is_some_and(|texts| awk_reads(&texts)) => Ok(Vec::new()),
        "jq" if literal_texts(args).is_some_and(|texts| jq_reads(&texts)) => Ok(Vec::new()),
        "python3" | "python"
            if literal_texts(args)
                .is_some_and(|texts| json_tool(&texts) == Some(JsonTool::Isolated)) =>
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
    if group.text == "issue" {
        return match command.text.as_str() {
            "view" | "list" | "status" => Ok(Vec::new()),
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

/// `repos/OWNER/REPO/issues/N` or `.../pulls/N`, alone or with one part that
/// lists what belongs to it: `comments`, `events` or `timeline`, and for a pull
/// request also `files` or `commits`. The owner and repository are
/// plain names or the `{owner}` and `{repo}` placeholders. No query, fragment,
/// escape or dot segment is accepted.
fn gh_api_read_endpoint(endpoint: &str) -> bool {
    let path = endpoint.strip_prefix('/').unwrap_or(endpoint);
    let name = |part: &str, placeholder: &str| {
        part == placeholder
            || (!part.is_empty()
                && !part.bytes().all(|b| b == b'.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    };
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    match path.split('/').collect::<Vec<_>>().as_slice() {
        [
            "repos",
            owner,
            repo,
            kind @ ("issues" | "pulls"),
            n,
            tail @ ..,
        ] => {
            name(owner, "{owner}")
                && name(repo, "{repo}")
                && number(n)
                && match tail {
                    [] | ["comments" | "events" | "timeline"] => true,
                    ["files" | "commits"] => *kind == "pulls",
                    _ => false,
                }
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

/// Strip only global options whose effects the path guard can account for.
/// Git applies each -C to the preceding directory; it does not change the
/// shell's directory or the base used for redirects and later commands.
fn git_global_options(
    words: &[Word],
    before: &Directories,
    root: Option<&str>,
    validate_root: bool,
    separate: bool,
) -> Result<(Vec<Word>, Directories, bool), ReadError> {
    let mut folders = before.clone();
    let mut changed_folders = Vec::new();
    let mut ambiguous_folder = false;
    let mut i = 1;
    while let Some(word) = words.get(i) {
        let text = word
            .literal()
            .map_err(|why| ReadError::Unknown(format!("cannot read git global option: {why}")))?;
        if !text.starts_with('-') {
            break;
        }
        // `git --version` as the last word prints the version, as `git version` does.
        if text == "--version" && i + 1 == words.len() {
            break;
        }
        if matches!(text, "-P" | "--no-pager" | "--no-optional-locks") {
            i += 1;
            continue;
        }
        if text == "-c" {
            let setting = words.get(i + 1).filter(|value| !value.ansi_escape);
            match setting.map(Word::literal) {
                Some(Ok(setting)) if display_git_config(setting) => {
                    i += 2;
                    continue;
                }
                Some(Ok(setting)) => {
                    let key = setting.split_once('=').map_or(setting, |(key, _)| key);
                    return Err(ReadError::Unknown(format!(
                        "git -c `{key}` is not a display key such as `color.ui`; omit it"
                    )));
                }
                _ => {
                    return Err(ReadError::Unknown(
                        "git -c needs a literal display key such as `color.ui=never`".into(),
                    ));
                }
            }
        }
        let (dir, consumed) = if text == "-C" {
            let value = words
                .get(i + 1)
                .ok_or_else(|| ReadError::Unknown("git -C needs a literal folder".into()))?;
            if value.ansi_escape {
                return Err(ReadError::Unknown(
                    "git -C has an encoded folder; write it literally".into(),
                ));
            }
            (
                value.literal().map_err(|why| {
                    ReadError::Unknown(format!("cannot read git -C folder: {why}"))
                })?,
                2,
            )
        } else {
            return Err(ReadError::Unknown(format!(
                "unsupported git global option `{text}`; omit it"
            )));
        };
        // A leading separator without a drive is rooted on the current Windows
        // drive or share, not relative to the previous -C folder.
        ambiguous_folder |= root.is_some_and(|root| has_drive(root) || root.starts_with("\\\\"))
            && dir.starts_with(['/', '\\']);
        let mut next = Vec::new();
        for cwd in &folders {
            union(&mut next, &[join_folder(cwd, dir)]);
        }
        changed_folders.extend(next.iter().cloned());
        folders = next;
        i += consumed;
    }
    if validate_root && ambiguous_folder {
        return Err(ReadError::Directory(
            "git -C has a Windows-rooted folder; use a drive-qualified or relative path".into(),
        ));
    }
    // Reads have no known worktree writes. For known writers, validate every
    // -C transition, including directories subsequently replaced by an absolute -C.
    if validate_root
        && words
            .get(i)
            .is_some_and(|word| matches!(word.text.as_str(), "rm" | "mv" | "restore" | "checkout"))
        && let Some(root) = root
    {
        for cwd in &changed_folders {
            if separate && separate_repository(root, cwd.as_deref()) {
                continue;
            }
            let paths = crate::resolve::resolve(root, cwd.as_deref(), ".").map_err(|_| {
                ReadError::Directory("git -C folder is not known to be inside the worktree".into())
            })?;
            if paths.text.iter().chain(&paths.written).any(|path| {
                path.split('/')
                    .next()
                    .is_some_and(|part| part.eq_ignore_ascii_case(".git"))
            }) {
                return Err(ReadError::Directory(
                    "git -C cannot use the repository's .git folder".into(),
                ));
            }
            check_git_folder(root, cwd.as_deref())?;
        }
    }
    let mut parsed = vec![words[0].clone()];
    parsed.extend_from_slice(&words[i..]);
    Ok((parsed, folders, ambiguous_folder))
}

/// True when the folder is the top of a separate repository outside the worktree, and
/// git there can only write below that folder. The proof reads the repository without
/// running git and fails closed:
///
/// - the folder exists, and neither it nor the worktree contains the other;
/// - its `.git` is a real folder that git accepts as a repository, so git does not
///   search the parent folders;
/// - it is not a linked worktree, and its config sets only keys on a short list. So
///   `core.worktree`, includes, filters, hooks paths and `extensions.worktreeConfig`
///   are refused;
/// - its hooks folder holds only `*.sample` files.
///
/// Global and system config cannot move the worktree. They belong to the person.
fn separate_repository(root: &str, cwd: Option<&str>) -> bool {
    use std::path::Path;
    let Ok(root) = Path::new(root).canonicalize() else {
        return false;
    };
    let Ok(dir) = root.join(cwd.unwrap_or(".")).canonicalize() else {
        return false;
    };
    if dir.starts_with(&root) || root.starts_with(&dir) {
        return false;
    }
    let git = dir.join(".git");
    let real_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !real_dir(&git) || !git.join("objects").is_dir() || !git.join("refs").is_dir() {
        return false;
    }
    for name in ["commondir", "gitdir", "config.worktree"] {
        if !matches!(std::fs::symlink_metadata(git.join(name)), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            return false;
        }
    }
    let head = std::fs::symlink_metadata(git.join("HEAD"))
        .is_ok_and(|meta| meta.is_file())
        .then(|| std::fs::read_to_string(git.join("HEAD")).ok())
        .flatten();
    if !head.is_some_and(|head| valid_head(head.trim_end())) {
        return false;
    }
    let config = git.join("config");
    if !std::fs::symlink_metadata(&config)
        .is_ok_and(|meta| meta.is_file() && meta.len() <= 64 * 1024)
    {
        return false;
    }
    if !std::fs::read_to_string(&config).is_ok_and(|text| plain_repository_config(&text)) {
        return false;
    }
    match std::fs::read_dir(git.join("hooks")) {
        Ok(entries) => entries.into_iter().all(|entry| {
            entry.is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".sample"))
            })
        }),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound && !git.join("hooks").exists(),
    }
}

fn valid_head(head: &str) -> bool {
    head.strip_prefix("ref: refs/").is_some_and(|name| {
        !name.is_empty() && !name.contains("..") && name.bytes().all(|b| b > b' ' && b != 0x7f)
    }) || (matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// True when every line of a repository config is blank, a comment, a section header
/// or a key on the list below. These keys run no program and do not move the worktree.
fn plain_repository_config(text: &str) -> bool {
    const KEYS: &[(&str, &[&str])] = &[
        (
            "core",
            &[
                "repositoryformatversion",
                "filemode",
                "bare",
                "logallrefupdates",
                "ignorecase",
                "precomposeunicode",
                "symlinks",
                "autocrlf",
                "eol",
                "safecrlf",
            ],
        ),
        ("remote", &["url", "pushurl", "fetch", "tagopt"]),
        ("branch", &["remote", "merge", "rebase"]),
        ("user", &["name", "email"]),
        ("commit", &["gpgsign"]),
        ("tag", &["gpgsign"]),
        ("extensions", &["objectformat"]),
        ("init", &["defaultbranch"]),
    ];
    let mut section: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        // A continued value could hide the next line from this reading.
        if line.ends_with('\\') {
            return false;
        }
        if let Some(header) = line.strip_prefix('[') {
            let Some(header) = header.strip_suffix(']') else {
                return false;
            };
            // Only `[name]` and `[name "subsection"]`; no dotted or nested forms.
            let (name, sub) = match header.split_once(' ') {
                Some((name, sub)) => (name, Some(sub)),
                None => (header, None),
            };
            let name = name.to_ascii_lowercase();
            let has_sub = matches!(name.as_str(), "remote" | "branch");
            let sub_ok = sub.is_some_and(|sub| {
                sub.len() >= 2
                    && sub.starts_with('"')
                    && sub.ends_with('"')
                    && !sub[1..sub.len() - 1].contains(['"', '\\'])
            });
            if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || has_sub != sub_ok
                || (!has_sub && sub.is_some())
            {
                return false;
            }
            section = Some(name);
            continue;
        }
        let key = line
            .split(['=', ' ', '\t'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let allowed = section.as_deref().is_some_and(|section| {
            KEYS.iter()
                .any(|(name, keys)| *name == section && keys.contains(&key.as_str()))
        });
        if !allowed {
            return false;
        }
    }
    true
}

// A nested repository can select a different worktree or executable config.
// Do not run git there based on path checks for the enclosing repository.
fn check_git_folder(root: &str, cwd: Option<&str>) -> Result<(), ReadError> {
    use std::path::Path;
    let root = Path::new(root);
    if !root.is_dir() {
        return Ok(());
    }
    let unknown = || {
        ReadError::Directory(
            "cannot inspect the git -C folder; use an existing folder in this worktree".into(),
        )
    };
    let root = root.canonicalize().map_err(|_| unknown())?;
    let dir = root
        .join(cwd.unwrap_or("."))
        .canonicalize()
        .map_err(|_| unknown())?;
    if !dir.starts_with(&root) {
        return Err(unknown());
    }
    for ancestor in dir.ancestors().take_while(|dir| *dir != root) {
        match std::fs::symlink_metadata(ancestor.join(".git")) {
            Ok(_) => {
                return Err(ReadError::Directory(
                    "git -C enters a nested repository; run git from the intended worktree".into(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unknown()),
        }
        if ancestor.join("HEAD").is_file()
            && ancestor.join("objects").is_dir()
            && ancestor.join("refs").is_dir()
        {
            return Err(ReadError::Directory(
                "git -C enters a bare repository; run git from the intended worktree".into(),
            ));
        }
    }
    Ok(())
}

/// Whether `args`, the words after `git` and its global options, are exactly the
/// literal `--version`. It prints the version and reads no repository.
fn git_version(args: &[Word]) -> bool {
    matches!(args, [only] if only.plain && only.text == "--version")
}

/// `git rm|mv|checkout|restore` write their path arguments; a few commands
/// only read.
fn git(args: &[Word]) -> Result<Vec<String>, String> {
    let Some(subcommand) = args.first() else {
        return Err("git with no command".into());
    };
    if subcommand.text.starts_with('-') && !git_version(args) {
        return Err("git with an option before its command".into());
    }
    let rest = &args[1..];
    let sub = subcommand.text.as_str();
    if git_version(args) {
        return Ok(Vec::new());
    }
    if GIT_READ_ONLY.contains(&sub) {
        // `--output=<file>` writes a file, and a git that reads short forms reads
        // `--out` the same way. A longer name, such as `--output-indicator-new`, is
        // a display option.
        if rest.iter().any(|a| {
            a.text.strip_prefix("--").is_some_and(|long| {
                spells_long_option(
                    long.split_once('=').map_or(long, |(key, _)| key),
                    &["output"],
                )
            })
        }) {
            return Err(format!("git {sub} with an output file"));
        }
        // `git grep -O<program>` runs the program. Git reads the long name by any
        // unique prefix.
        if sub == "grep"
            && rest.iter().take_while(|a| a.text != "--").any(|a| {
                // The option may sit in a cluster of short options, such as `-nO`.
                (a.text.starts_with('-') && !a.text.starts_with("--") && a.text.contains('O'))
                    || a.text.strip_prefix("--").is_some_and(|long| {
                        spells_long_option(
                            long.split_once('=').map_or(long, |(key, _)| key),
                            &["open-files-in-pager"],
                        )
                    })
            })
        {
            return Err("git grep with a program to open files".into());
        }
        Ok(Vec::new())
    } else if (sub == "branch"
        && rest.len() == 1
        && matches!(rest[0].literal()?, "--show-current" | "--list"))
        || (sub == "worktree"
            && rest
                .first()
                .is_some_and(|word| word.literal() == Ok("list")))
    {
        Ok(Vec::new())
    } else if matches!(sub, "checkout" | "restore") {
        Ok(git_restore(sub, rest)?.targets)
    } else if sub == "rm" {
        let mut options_end = false;
        for word in rest {
            if !options_end && word.text == "--" {
                options_end = true;
            } else if !options_end && word.text.starts_with("--") {
                git_rm_long_option(&word.text)?;
            }
        }
        operands(rest, &[])
    } else if sub == "mv" {
        operands(rest, &[])
    } else {
        Err(format!("git {sub}"))
    }
}

fn git_rm_long_option(option: &str) -> Result<(), String> {
    const OPTIONS: &[&str] = &[
        "dry-run",
        "quiet",
        "cached",
        "force",
        "ignore-unmatch",
        "sparse",
        "pathspec-file-nul",
        "pathspec-from-file",
    ];
    let name = option.split_once('=').map_or(option, |(name, _)| name);
    let name = name.strip_prefix("--").unwrap_or(name);
    let name = name.strip_prefix("no-").unwrap_or(name);
    let found = if OPTIONS.contains(&name) {
        Some(name)
    } else {
        let mut matches = OPTIONS
            .iter()
            .filter(|candidate| candidate.starts_with(name));
        let first = matches.next().copied();
        if matches.next().is_some() {
            None
        } else {
            first
        }
    };
    match found {
        Some("pathspec-from-file") => {
            Err("git rm --pathspec-from-file has unknown paths; name the paths directly".into())
        }
        Some(_) if !option.contains('=') => Ok(()),
        _ => Err(format!(
            "unknown or ambiguous git rm option {option}; use a supported plain option"
        )),
    }
}

#[derive(Default)]
struct Removal {
    operands: Vec<String>,
    places: Vec<String>,
    worktree: bool,
}

fn recursive_removal(words: &[Word]) -> Result<Removal, String> {
    let program = program_name(&words[0])?;
    let git = program == "git" && words.get(1).is_some_and(|word| word.text == "rm");
    let args = if program == "rm" {
        &words[1..]
    } else if git {
        &words[2..]
    } else {
        return Ok(Removal::default());
    };
    let recursive = args
        .iter()
        .take_while(|word| word.text != "--")
        .any(|word| {
            let text = word.text.as_str();
            if text.starts_with("--") {
                !git && "--recursive".starts_with(text)
            } else {
                text.starts_with('-')
                    && text[1..].contains(if git { &['r'][..] } else { &['r', 'R'][..] })
            }
        });
    let mut removal = Removal::default();
    let mut pathspecs = Vec::new();
    for operand in operands(args, &[])? {
        if git
            && (operand.starts_with(':')
                || operand.contains(['*', '?', '[', '\\'])
                || recursive && operand.split('/').any(|part| part == ".."))
        {
            pathspecs.push(operand);
        } else if recursive {
            removal.operands.push(operand);
        }
    }
    let (places, worktree) = pathspec_places(&pathspecs);
    removal.places = places.into_iter().map(|place| place.raw).collect();
    removal.worktree = worktree;
    Ok(removal)
}

#[derive(Default)]
struct GitRestore {
    targets: Vec<String>,
    places: Vec<PathspecPlace>,
    worktree: bool,
}

#[derive(Clone, Copy)]
enum GitRestoreOption {
    Flag,
    Value,
    OptionalValue,
}

/// Git 2.56's checkout/restore option lists, including their negated forms.
/// Keep the complete lists: an omitted name could make a prefix falsely unique.
fn git_restore_long_option(
    checkout: bool,
    option: &str,
) -> Result<(&'static str, GitRestoreOption, bool), String> {
    use GitRestoreOption::*;
    const COMMON: &[(&str, GitRestoreOption)] = &[
        ("quiet", Flag),
        ("recurse-submodules", OptionalValue),
        ("progress", Flag),
        ("merge", Flag),
        ("conflict", Value),
        ("ours", Flag),
        ("theirs", Flag),
        ("patch", Flag),
        ("unified", Value),
        ("inter-hunk-context", Value),
        ("ignore-skip-worktree-bits", Flag),
        ("pathspec-from-file", Value),
        ("pathspec-file-nul", Flag),
    ];
    const CHECKOUT: &[(&str, GitRestoreOption)] = &[
        ("guess", Flag),
        ("overlay", Flag),
        ("auto-advance", Flag),
        ("detach", Flag),
        ("track", OptionalValue),
        ("force", Flag),
        ("orphan", Value),
        ("overwrite-ignore", Flag),
        ("ignore-other-worktrees", Flag),
    ];
    const RESTORE: &[(&str, GitRestoreOption)] = &[
        ("source", Value),
        ("staged", Flag),
        ("worktree", Flag),
        ("ignore-unmerged", Flag),
        ("overlay", Flag),
    ];
    let name = option.strip_prefix("--").unwrap_or(option);
    let (name, negated) = name
        .strip_prefix("no-")
        .map_or((name, false), |name| (name, true));
    let options = COMMON
        .iter()
        .chain(if checkout { CHECKOUT } else { RESTORE });
    let mut found = None;
    let mut ambiguous = false;
    for &(candidate, kind) in options {
        if negated
            && matches!(
                candidate,
                "ours" | "theirs" | "unified" | "inter-hunk-context"
            )
        {
            continue;
        }
        if candidate == name {
            return Ok((candidate, if negated { Flag } else { kind }, negated));
        }
        if candidate.starts_with(name) {
            ambiguous |= found.is_some();
            found = Some((candidate, if negated { Flag } else { kind }, negated));
        }
    }
    if ambiguous {
        return Err(format!(
            "ambiguous git option {option}; spell out the option"
        ));
    }
    found.ok_or_else(|| format!("unknown git option {option}; use a supported plain option"))
}

fn git_restore_value(
    sub: &str,
    name: &str,
    attached: Option<&str>,
    args: &mut std::slice::Iter<'_, Word>,
) -> Result<(), String> {
    let value = match attached {
        Some(value) => value,
        None => args
            .next()
            .ok_or_else(|| format!("git {sub} {name} needs a value"))?
            .literal()?,
    };
    if value.is_empty() || value.starts_with('-') {
        return Err(format!("git {sub} {name} needs a plain nonempty value"));
    }
    Ok(())
}

/// Git pathspecs may restore links absent from disk, not just ordinary files.
fn git_restore(sub: &str, args: &[Word]) -> Result<GitRestore, String> {
    let checkout = sub == "checkout";
    let mut restore = GitRestore::default();
    let mut args = args.iter();
    let mut options_end = false;
    let mut branch_without_start = false;
    let mut ref_before_end = false;
    let mut forced = false;
    let mut patch = false;
    while let Some(word) = args.next() {
        let text = word.literal()?;
        if !options_end && text == "--" {
            options_end = true;
            if checkout {
                // The last operand before -- is a ref, never a pathspec.
                ref_before_end = restore.targets.pop().is_some();
            }
        } else if !options_end && text.starts_with("--") {
            let (name, attached) = text
                .split_once('=')
                .map_or((text, None), |(name, value)| (name, Some(value)));
            let (name, kind, negated) = git_restore_long_option(checkout, name)?;
            if name == "pathspec-from-file" && !negated {
                return Err(format!(
                    "git {sub} --pathspec-from-file has unknown paths; name the paths directly"
                ));
            }
            branch_without_start |= checkout && !negated && matches!(name, "orphan" | "detach");
            match name {
                "force" => forced = !negated,
                "patch" => patch = !negated,
                _ => {}
            }
            match kind {
                GitRestoreOption::Value => git_restore_value(sub, name, attached, &mut args)?,
                GitRestoreOption::Flag if attached.is_some() => {
                    return Err(format!("git {sub} --{name} takes no value"));
                }
                _ => {}
            }
        } else if !options_end && text.starts_with('-') && text != "-" {
            for (at, flag) in text[1..].char_indices() {
                branch_without_start |= checkout && matches!(flag, 'b' | 'B' | 'd');
                forced |= checkout && flag == 'f';
                patch |= flag == 'p';
                if flag == 'U' || checkout && matches!(flag, 'b' | 'B') || !checkout && flag == 's'
                {
                    let value = &text[1 + at + flag.len_utf8()..];
                    git_restore_value(
                        sub,
                        &format!("-{flag}"),
                        (!value.is_empty()).then_some(value),
                        &mut args,
                    )?;
                    break;
                }
            }
        } else {
            restore.targets.push(text.into());
        }
    }
    restore.worktree = if checkout {
        (!options_end && restore.targets.len() == 1)
            || (restore.targets.is_empty() && (!branch_without_start || forced || ref_before_end))
    } else {
        patch && restore.targets.is_empty()
    };
    let (places, worktree) = pathspec_places(&restore.targets);
    restore.places = places;
    restore.worktree |= worktree;
    Ok(restore)
}

struct PathspecPlace {
    raw: String,
    glob: bool,
}

fn pathspec_places(paths: &[String]) -> (Vec<PathspecPlace>, bool) {
    let mut places = Vec::new();
    let mut worktree = false;
    for path in paths {
        if path.starts_with(':') {
            worktree = true;
        } else if let Some(glob) = path.find(['*', '?', '[', '\\']) {
            if path[glob..].split('/').any(|part| part == "..") {
                worktree = true;
                continue;
            }
            let folder = path[..glob].rsplit_once('/').map_or(".", |(folder, _)| {
                if folder.is_empty() { "/" } else { folder }
            });
            places.push(PathspecPlace {
                raw: folder.into(),
                glob: true,
            });
        } else {
            places.push(PathspecPlace {
                raw: path.clone(),
                glob: false,
            });
        }
    }
    (places, worktree)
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
mod arithmetic_expansion_tests {
    use super::{arithmetic_expansion, tokenise};

    #[test]
    fn refuses_forms_that_read_a_value_as_arithmetic() {
        for (command, form) in [
            ("echo $[v]", "`$[…]`"),
            ("echo $[ v ]", "`$[…]`"),
            ("echo $[1+v]", "`$[…]`"),
            ("echo \"$[v]\"", "`$[…]`"),
            ("x=$[v]", "`$[…]`"),
            ("x=\"$[1+v]\"", "`$[…]`"),
            ("echo $\\\n[v]", "`$[…]`"),
            ("echo \"$\\\n\\\n[v]\"", "`$[…]`"),
            ("echo ${a[v]}", "array subscript"),
            ("echo ${#a[v]}", "array subscript"),
            ("echo ${!a[v]}", "array subscript"),
            ("echo ${a[$v]}", "array subscript"),
            ("echo ${a[${i}]}", "array subscript"),
            ("echo ${a[1+1]}", "array subscript"),
            ("echo ${a[v]:-x}", "array subscript"),
            ("echo ${x:-${a[v]}}", "array subscript"),
            ("echo $\\\n{a[v]}", "array subscript"),
            ("echo ${x:v}", "substring"),
            ("echo ${x: v}", "substring"),
            ("echo ${x:0:v}", "substring"),
            ("echo ${x:$n}", "substring"),
            ("echo ${@:v}", "substring"),
            ("echo ${a[@]:v}", "substring"),
            ("echo ${!v}", "indirect"),
            ("echo ${!v:-x}", "indirect"),
            ("echo ${!v@Q}", "indirect"),
            ("echo ${x", "does not read"),
            ("echo ${}", "does not read"),
            ("echo ${ x}", "does not read"),
            ("echo ${a\\\n[v]}", "does not read"),
            ("echo \"${x:-\"'\"}\" $(date) \"${x:-\"'\"}\"", "a quote"),
            ("echo ${x:-'a'}", "a quote"),
            ("echo ${x:-${y}\"a\"}", "a quote"),
            ("echo ${x:-`date`}", "a quote"),
            ("echo ${x:-{}", "lone `{`"),
            ("echo ${x:-${y}", "does not read"),
            ("echo ${w@P}", "`${…@P}`"),
            ("x=${w@P}", "`${…@P}`"),
            ("echo \"${a[0]:-${v@P}}\"", "`${…@P}`"),
            ("echo ${x/p/${v@P}}", "`${…@P}`"),
            ("echo ${x@Px}", "`${…@P}`"),
        ] {
            let why = tokenise(command).expect_err(command);
            assert!(why.contains(form), "{command}: {why}");
        }
    }

    #[test]
    fn keeps_forms_that_read_no_value_as_arithmetic() {
        for command in [
            "echo $v ${v} \"$v\" $1 ${10} $# $@ $* $? $$ $! $-",
            "echo ${x:-a} ${x:=a} ${x:+a} ${x:?a} ${x-a} ${x+a}",
            "echo ${#x} ${#} ${#@} ${x%.rs} ${x%%/*} ${x#*/} ${x/a/b} ${x^^} ${x,} ${x@Q}",
            "echo ${x@E} ${x@A} ${a[@]@K} ${x@a} ${x@U} ${x@u} ${x@L} ${x:-${y:-z}} ${x/\\//_}",
            "echo ${a[@]} ${a[*]} ${a[0]} ${a[-1]} ${#a[@]} ${a[@]:1:2}",
            "echo ${x: -1} ${x:1:2} ${x:1} ${x::2}",
            "echo \"${!a[@]}\" ${!a[*]} ${!prefix@} ${!prefix*}",
            "echo $v[1] $a[v]",
        ] {
            assert!(tokenise(command).is_ok(), "{command}");
            let masked = crate::broad::mask_quoted_globs(command);
            assert!(tokenise(&masked).is_ok(), "{masked}");
        }
        assert_eq!(arithmetic_expansion("(date)".chars()), None);
        assert_eq!(arithmetic_expansion("'x'".chars()), None);
    }
}
