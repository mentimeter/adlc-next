//! The tokeniser: words, separators, redirects and simple commands.

use super::*;

/// A word of the command line, after quotes and escapes are read.
#[derive(Debug, Default, Clone)]
pub(super) struct Word {
    pub(super) text: String,
    /// The NAME= prefix was unquoted; quoting its value does not change this.
    pub(super) assignment: bool,
    /// No quote or escape was used in the word.
    pub(super) plain: bool,
    /// A `$` the shell would expand.
    pub(super) dollar: bool,
    /// An unquoted `*`, `?`, `[`, `{` or `}`.
    pub(super) glob: bool,
    /// The word starts with an unquoted `~`.
    pub(super) tilde: bool,
    /// An unquoted `~` after `=` or `:` in an assignment value.
    pub(super) assignment_tilde: bool,
    /// A path-character escape inside an unquoted `$'…'` segment.
    pub(super) ansi_escape: bool,
    /// An unquoted `\` escape, which cmd reads as a folder separator.
    pub(super) backslash: bool,
    /// Each character is in single quotes, or is an unquoted ASCII letter or digit or one
    /// of `_./:,@%+=-`. See [`single_quoted_words`].
    pub(super) simple: bool,
}

impl Word {
    pub(super) fn new() -> Word {
        Word {
            plain: true,
            simple: true,
            ..Word::default()
        }
    }

    /// The text of a word that the shell takes as it is, or why it does not.
    pub(super) fn literal(&self) -> Result<&str, String> {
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
pub(super) enum Sep {
    Semi,
    Newline,
    And,
    Or,
    Pipe,
    Background,
}

/// A redirect operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Redirect {
    /// `>`, `>>`, `>|`, `&>`, `&>>`: the next word is written.
    Write,
    /// `>&`: the next word is written unless it is a descriptor or `-`.
    Duplicate,
    /// `<`, `<<<`, `<&`: nothing is written.
    Read,
}

#[derive(Debug)]
pub(super) enum Token {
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
pub(super) fn arithmetic_expansion(rest: impl Iterator<Item = char>) -> Option<&'static str> {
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
pub(super) fn tokenise(command: &str) -> Result<Vec<Token>, String> {
    read_tokens(command, &mut false)
}

/// [`tokenise`], which also sets `skipped` when it drops a comment or a line continuation.
pub(super) fn read_tokens(command: &str, skipped: &mut bool) -> Result<Vec<Token>, String> {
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
                *skipped = true;
                while chars.peek().is_some_and(|&next| next != '\n') {
                    chars.next();
                }
            }
            '\\' => match chars.next() {
                None => return Err("the command ends with a backslash".into()),
                Some('\n') => *skipped = true,
                Some(escaped) => {
                    let w = word.get_or_insert_with(Word::new);
                    w.plain = false;
                    w.simple = false;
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
                w.simple = false;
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
                w.simple = false;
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
                w.simple = false;
                w.text.push(c);
            }
            '~' => {
                let starts_word = word.is_none();
                let w = word.get_or_insert_with(Word::new);
                w.tilde |= starts_word;
                w.simple = false;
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
            other => {
                let w = word.get_or_insert_with(Word::new);
                w.simple &= other.is_ascii_alphanumeric() || "_./:,@%+-".contains(other);
                w.text.push(other);
            }
        }
    }
    flush(&mut word, &mut tokens);
    Ok(tokens)
}

/// Whether each `HOME` in `command` starts the file word of a redirect, as `$HOME/…`,
/// `${HOME}/…` or `"$HOME/…"`, and the line has no here-document. Only then may a guard
/// read the line with the home folder in place of `$HOME` (contract section 8, "Writes
/// outside the worktree"). A program path, a test word or the text of a here-document keeps
/// its expansion unknown.
pub(crate) fn home_starts_redirect_targets_only(command: &str) -> bool {
    if command.contains("<<") {
        return false;
    }
    let Ok(tokens) = tokenise(command) else {
        return false;
    };
    let mut found = 0;
    let mut after_redirect = false;
    for token in &tokens {
        after_redirect = match token {
            Token::Redirect(_) => true,
            Token::Word(word) => {
                if after_redirect
                    && (word.text.starts_with("$HOME/") || word.text.starts_with("${HOME}/"))
                    && word.text.matches("HOME").count() == 1
                {
                    found += 1;
                }
                false
            }
            _ => false,
        };
    }
    found > 0 && found == command.matches("HOME").count()
}

/// One simple command with its redirects, and the separators around it.
#[derive(Debug, Default, Clone)]
pub(super) struct Command {
    pub(super) words: Vec<Word>,
    pub(super) redirects: Vec<(Redirect, Word)>,
    pub(super) before: Option<Sep>,
    pub(super) after: Option<Sep>,
}

/// The number of words that a literal GNU `timeout` prefix takes at the start of
/// `words`: the program name, its options and the duration. `None` when any of them is
/// not literal, an option is unknown, the duration is not a plain number with an
/// optional `s`, `m`, `h` or `d` suffix, or no command follows. Then the caller keeps
/// the words, and the command stays unknown.
pub(super) fn timeout_prefix_len(words: &[Word]) -> Option<usize> {
    let at = timeout_words(words)?;
    // Only programs whose reading needs no wrapper rules lose the prefix: test runners,
    // git and the read-only programs. A builtin such as `cd` does not move the shell under
    // `timeout`, and a wrapped `cp`, `mv` or link keeps its own denial (contract section 8).
    let program = words[at].literal().ok()?;
    let name = normalized_program_name(program);
    (!program.contains(['/', '\\'])
        && (is_runner(name)
            || name == "git"
            || READ_ONLY.contains(&name)
            || READ_ONLY_FORMS.contains(&name)))
    .then_some(at)
}

/// The number of words of a literal GNU `timeout` prefix at the start of `words`, whatever
/// program follows: the program name, its options and the duration. `None` as in
/// [`timeout_prefix_len`], or when the next word is not a literal program name.
pub(super) fn timeout_words(words: &[Word]) -> Option<usize> {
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
    literal(at)?;
    Some(at)
}

/// `line` without a literal `timeout` prefix of [`timeout_words`] on its first command, when
/// each word of the prefix is plain, with no quote or escape. The prefix wraps only that
/// command, so the rest of the line stays as it is. `None` when the first command has no such
/// prefix or starts with an assignment. A planning step judges the command that the prefix
/// wraps (contract section 8, "Commands under `timeout`").
pub(crate) fn without_plain_timeout(line: &str) -> Option<String> {
    let part = line;
    let commands = tokenise(part).and_then(split_commands).ok()?;
    let command = commands.first()?;
    let len = timeout_words(&command.words)?;
    let prefix = &command.words[..len];
    if prefix.iter().any(|word| !word.plain || word.assignment) {
        return None;
    }
    let mut rest = part.trim_start();
    for word in prefix {
        rest = rest.strip_prefix(word.text.as_str())?;
        if !rest.starts_with([' ', '\t']) {
            return None;
        }
        rest = rest.trim_start_matches([' ', '\t']);
    }
    Some(rest.to_owned())
}

/// `cmd` without a literal `timeout` prefix of [`timeout_prefix_len`], after any
/// leading assignments. The assignments stay, since `timeout` passes them on.
pub(super) fn without_timeout(mut cmd: Command) -> Command {
    let assignments = cmd.words.len() - skip_assignments(&cmd.words).len();
    if let Some(len) = timeout_prefix_len(&cmd.words[assignments..]) {
        cmd.words.drain(assignments..assignments + len);
    }
    cmd
}

/// Whether `word` is the plain keyword `text`.
fn plain_keyword(word: &Word, text: &str) -> bool {
    word.plain && !word.backslash && !word.ansi_escape && word.literal() == Ok(text)
}

/// The commands of a `for` loop over plain words, with the loop body in place of the loop.
/// `None` when a `for` loop cannot be read: a header with an expansion, no `do` or `done`,
/// a redirect on the loop, or a body without a command.
pub(super) fn expand_for_loops(commands: Vec<Command>) -> Option<Vec<Command>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < commands.len() {
        let header = commands[at].clone();
        let is_for = header
            .words
            .first()
            .is_some_and(|word| plain_keyword(word, "for"));
        if !is_for {
            out.push(header);
            at += 1;
            continue;
        }
        if !header.redirects.is_empty()
            || header.words.len() < 3
            || !header.words[1].plain
            || !header.words[1].literal().is_ok_and(valid_loop_name)
            || !plain_keyword(&header.words[2], "in")
            || header.words[3..].iter().any(|word| {
                !word.plain || word.backslash || word.ansi_escape || word.literal().is_err()
            })
        {
            return None;
        }
        let before = header.before;
        at += 1;
        let do_command = commands.get(at)?.clone();
        if !do_command.redirects.is_empty()
            || !do_command
                .words
                .first()
                .is_some_and(|word| plain_keyword(word, "do"))
        {
            return None;
        }
        let mut body_command = if do_command.words.len() > 1 {
            let mut stripped = do_command;
            stripped.words.remove(0);
            stripped
        } else {
            at += 1;
            commands.get(at)?.clone()
        };
        let mut body = Vec::new();
        let mut nested = 0usize;
        let after;
        loop {
            let starts_for = body_command
                .words
                .first()
                .is_some_and(|word| plain_keyword(word, "for"));
            let starts_done = body_command
                .words
                .first()
                .is_some_and(|word| plain_keyword(word, "done"));
            if starts_for {
                nested += 1;
            }
            if starts_done {
                if nested == 0 {
                    if body_command.words.len() != 1 || !body_command.redirects.is_empty() {
                        return None;
                    }
                    after = body_command.after;
                    break;
                }
                nested -= 1;
            }
            if body_command
                .words
                .iter()
                .any(|word| word.dollar || word.ansi_escape || word.backslash)
            {
                return None;
            }
            body.push(body_command);
            at += 1;
            body_command = commands.get(at)?.clone();
        }
        if body.is_empty() {
            return None;
        }
        body[0].before = before;
        let last = body.len() - 1;
        body[last].after = after;
        let body = expand_for_loops(body)?;
        out.extend(body);
        at += 1;
    }
    Some(out)
}

fn valid_loop_name(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn split_commands(tokens: Vec<Token>) -> Result<Vec<Command>, String> {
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

#[cfg(test)]
mod timeout_prefix_tests {
    use super::*;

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
}
