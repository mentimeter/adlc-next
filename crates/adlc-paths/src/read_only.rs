//! Proof that a shell line only reads, for lines that the main shell reader
//! cannot read: command substitutions, plain variable assignments, variable
//! expansions and `for` loops (contract section 8, "Read-only substitutions
//! and loops").
//!
//! The proof accepts a small grammar and refuses everything else:
//!
//! - commands joined by `;`, newlines, `&&`, `||` and pipes;
//! - a simple command whose program is a literal name on the read-only list;
//! - a command made only of assignments to plain lower-case names;
//! - `for NAME in WORDS; do LIST; done`;
//! - `$NAME`, `${NAME}` and `$(LIST)` in words, also inside double quotes;
//! - `<(LIST)` as a whole word;
//! - read redirects, descriptor copies, and writes to the discard files.
//!
//! In the build steps, [`proven_in_build`] also accepts `which`, a bare `env`,
//! `sleep` with literal durations, `( LIST )` subshells, `while` or `until`
//! wait loops, `!` before a pipeline and `jq` reads with file globs (contract
//! section 8, "Read-only forms in build steps").
//!
//! The proof never names paths. A line that it accepts writes nothing, so the
//! caller treats it as a read.

use crate::shell::{DISCARDS, READ_ONLY, READ_ONLY_FORMS, reads_only};

/// The most nested substitutions and loops one line may hold.
const MAX_DEPTH: usize = 8;

/// Lower-case names that zsh ties to program lookup, folders, files or the
/// shell's own tables. An assignment to one of them can change what a later
/// command runs or reads, so the proof refuses it.
const SPECIAL_NAMES: &[&str] = &[
    "aliases",
    "argv",
    "builtins",
    "cdpath",
    "commands",
    "dis_aliases",
    "dis_builtins",
    "dis_functions",
    "dis_galiases",
    "dis_reswords",
    "dis_saliases",
    "fignore",
    "fpath",
    "functions",
    "galiases",
    "histchars",
    "history",
    "mailpath",
    "manpath",
    "mapfile",
    "module_path",
    "modules",
    "nameddirs",
    "options",
    "parameters",
    "path",
    "pipestatus",
    "prompt",
    "psvar",
    "reswords",
    "saliases",
    "signals",
    "status",
    "userdirs",
    "watch",
];

/// True when the proof shows that `command` only runs read-only programs and
/// writes no file.
pub(crate) fn proven(command: &str) -> bool {
    proof(command, false).is_some()
}

/// True when the proof holds and the line has no plain assignment such as `x=1`. A `for`
/// loop is fine: its variable is a plain lower-case name and its body passes the same
/// proof. The planning steps accept only such lines.
pub(crate) fn proven_without_assignments(command: &str) -> bool {
    parse(command, false).is_some_and(|parser| !parser.plain_assignment)
}

/// [`proven`], with the build forms too: `which`, a bare `env`, `sleep`, `( LIST )`
/// subshells and `while` or `until` loops whose commands the proof accepts.
pub(crate) fn proven_in_build(command: &str) -> bool {
    proof(command, true).is_some()
}

/// [`proven_in_build`] for a line that assigns no variable, also not inside a subshell.
pub(crate) fn proven_in_build_without_assignments(command: &str) -> bool {
    proof(command, true).is_some_and(|assigned| !assigned)
}

/// True when the proof holds for `command`, with the build forms when `build` is set, and
/// every separator between its top-level commands is `&&`. So when a command before the
/// line fails, no part of the line runs.
pub(crate) fn proven_and_list(command: &str, build: bool) -> bool {
    parse(command, build).is_some_and(|parser| parser.and_only)
}

/// Whether the line assigned a variable, when the proof holds. `build` allows the
/// build forms.
fn proof(command: &str, build: bool) -> Option<bool> {
    parse(command, build).map(|parser| parser.assigned)
}

fn parse(command: &str, build: bool) -> Option<Parser> {
    if command.trim().is_empty()
        || command.contains(['\0', '\r'])
        || crate::broad::has_glob_markers(command)
    {
        return None;
    }
    let mut parser = Parser {
        chars: command.chars().collect(),
        at: 0,
        depth: 0,
        pending: None,
        assigned: false,
        plain_assignment: false,
        build,
        and_only: true,
        and_separator: false,
        substitution: None,
    };
    parser.list(Stop::End).ok().map(|_| parser)
}

type Proof<T> = Result<T, ()>;

#[derive(Debug, Default)]
struct Word {
    text: String,
    /// No quote or escape was used.
    plain: bool,
    /// The word holds an expansion or substitution.
    dollar: bool,
    /// An expansion or substitution outside quotes, which can become several words.
    unquoted_dollar: bool,
    /// An unquoted wildcard or brace.
    glob: bool,
    /// The word starts with an unquoted `~`.
    tilde: bool,
    /// The text before an unquoted `=` is a plain name.
    assignment: Option<String>,
    /// The word is only `$(…)`, and the substitution is one `git rev-parse` that prints
    /// object or branch names ([`crate::shell::git_names_revision`]).
    revision: bool,
}

impl Word {
    fn literal(&self) -> bool {
        !self.dollar && !self.glob && !self.tilde
    }

    fn keyword(&self, name: &str) -> bool {
        self.plain && self.literal() && self.text == name
    }

    /// A substitution that prints only revisions, as one word.
    fn revision_only(&self) -> bool {
        self.revision && self.text == "$(…)" && !self.glob && !self.tilde
    }
}

/// The commands of the innermost `$(…)` that the parser reads.
#[derive(Debug, Clone, Copy, Default)]
struct Substitution {
    commands: usize,
    revision: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Redirect {
    /// The next word is written.
    Write,
    /// `>&`: the next word is written unless it names a descriptor.
    Duplicate,
    /// Nothing is written. The next word names a file that is opened for reading.
    Read,
    /// `<<<`: the next word is a value for standard input. No file is opened.
    HereString,
}

#[derive(Debug)]
enum Token {
    Word(Word),
    /// `;`, a newline, `&&` or `||`.
    Next,
    Newline,
    /// `|` or `|&`.
    Pipe,
    Redirect(Redirect),
    /// The `(` that opens a subshell. Only the build forms accept it.
    Open,
    /// The `)` that closes a substitution or a subshell.
    Close,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The end of the line.
    End,
    /// The `)` of a substitution.
    Close,
    /// The `do` after the condition of a `while` or `until` loop.
    Do,
    /// The `done` of a loop.
    Done,
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    depth: usize,
    pending: Option<Token>,
    /// The line assigned a variable or ran a `for` loop.
    assigned: bool,
    /// The line holds a command made only of assignments, such as `x=1`.
    plain_assignment: bool,
    /// The build forms are allowed.
    build: bool,
    /// Every separator between top-level commands so far is `&&`.
    and_only: bool,
    /// The last [`Token::Next`] was `&&`.
    and_separator: bool,
    /// The innermost `$(…)` being read, if any.
    substitution: Option<Substitution>,
}

impl Parser {
    fn peek_char(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn take_char(&mut self) -> Option<char> {
        let c = self.peek_char();
        self.at += usize::from(c.is_some());
        c
    }

    fn take_if(&mut self, c: char) -> bool {
        let found = self.peek_char() == Some(c);
        self.at += usize::from(found);
        found
    }

    /// Whether the next character is `(`, after any line continuations.
    fn paren_follows(&self) -> bool {
        let mut at = self.at;
        while self.chars.get(at) == Some(&'\\') && self.chars.get(at + 1) == Some(&'\n') {
            at += 2;
        }
        self.chars.get(at) == Some(&'(')
    }

    fn push_back(&mut self, token: Token) {
        debug_assert!(self.pending.is_none());
        self.pending = Some(token);
    }

    /// Commands up to `stop`, which is consumed. Returns whether the list held at least
    /// one pipeline.
    fn list(&mut self, stop: Stop) -> Proof<bool> {
        let mut parsed = false;
        loop {
            match self.token()? {
                Token::Newline => continue,
                Token::End if stop == Stop::End => return Ok(parsed),
                Token::Close if stop == Stop::Close => return Ok(parsed),
                Token::Word(word) if stop == Stop::Do && word.keyword("do") => return Ok(parsed),
                Token::Word(word) if stop == Stop::Done && word.keyword("done") => {
                    return Ok(parsed);
                }
                token => self.push_back(token),
            }
            self.pipeline()?;
            parsed = true;
            match self.token()? {
                Token::Next if self.and_separator => {}
                Token::Next | Token::Newline => {
                    if self.depth == 0 {
                        self.and_only = false;
                    }
                }
                token @ (Token::End | Token::Close) => self.push_back(token),
                _ => return Err(()),
            }
        }
    }

    fn pipeline(&mut self) -> Proof<()> {
        // `!` before a pipeline only inverts its exit status. Only the build forms accept
        // it, for a wait loop such as `while ! test -s out.log; do sleep 1; done`.
        if self.build {
            match self.token()? {
                Token::Word(word) if word.keyword("!") => {}
                token => self.push_back(token),
            }
        }
        loop {
            self.command()?;
            match self.token()? {
                Token::Pipe => loop {
                    match self.token()? {
                        Token::Newline => continue,
                        token => {
                            self.push_back(token);
                            break;
                        }
                    }
                },
                token => {
                    self.push_back(token);
                    return Ok(());
                }
            }
        }
    }

    fn command(&mut self) -> Proof<()> {
        match self.token()? {
            Token::Word(word) if word.keyword("for") => self.for_loop(),
            Token::Word(word) if word.keyword("while") || word.keyword("until") => {
                self.condition_loop()
            }
            Token::Open => self.subshell(),
            token => {
                self.push_back(token);
                self.simple()
            }
        }
    }

    /// `for NAME in WORDS; do LIST; done`. The words may hold substitutions,
    /// which the lexer proves while it reads them.
    fn for_loop(&mut self) -> Proof<()> {
        self.nest()?;
        self.assigned = true;
        let Token::Word(name) = self.token()? else {
            return Err(());
        };
        if !(name.plain && name.literal() && assignable(&name.text)) {
            return Err(());
        }
        match self.token()? {
            Token::Word(word) if word.keyword("in") => {}
            _ => return Err(()),
        }
        loop {
            match self.token()? {
                Token::Word(_) => {}
                Token::Next | Token::Newline => break,
                _ => return Err(()),
            }
        }
        loop {
            match self.token()? {
                Token::Newline => {}
                Token::Word(word) if word.keyword("do") => break,
                _ => return Err(()),
            }
        }
        self.list(Stop::Done)?;
        self.depth -= 1;
        Ok(())
    }

    /// `while LIST; do LIST; done` or `until LIST; do LIST; done`, only with the build
    /// forms. The condition and the body follow the same rules as any other list, so a
    /// wait loop that tests a file, sleeps and prints passes. The condition holds at least
    /// one command. After `done`, only a redirect that writes no file may follow, such as
    /// `2>/dev/null` or `2>&1`.
    fn condition_loop(&mut self) -> Proof<()> {
        if !self.build {
            return Err(());
        }
        self.nest()?;
        // An empty condition, also one split from `do` by newlines, is refused.
        if !self.list(Stop::Do)? {
            return Err(());
        }
        self.list(Stop::Done)?;
        self.depth -= 1;
        loop {
            match self.token()? {
                Token::Redirect(kind) => {
                    let Token::Word(target) = self.token()? else {
                        return Err(());
                    };
                    if !safe_redirect(kind, &target) {
                        return Err(());
                    }
                }
                token => {
                    self.push_back(token);
                    return Ok(());
                }
            }
        }
    }

    /// `( LIST )`, only with the build forms. A redirect after the `)` is refused.
    fn subshell(&mut self) -> Proof<()> {
        if !self.build {
            return Err(());
        }
        self.nest()?;
        self.list(Stop::Close)?;
        self.depth -= 1;
        Ok(())
    }

    fn simple(&mut self) -> Proof<()> {
        let mut words: Vec<Word> = Vec::new();
        loop {
            match self.token()? {
                Token::Word(word) => words.push(word),
                Token::Redirect(kind) => {
                    let Token::Word(target) = self.token()? else {
                        return Err(());
                    };
                    if !safe_redirect(kind, &target) {
                        return Err(());
                    }
                }
                token => {
                    self.push_back(token);
                    break;
                }
            }
        }
        let assignments = words
            .iter()
            .take_while(|word| word.assignment.is_some())
            .count();
        for word in &words[..assignments] {
            if !word.assignment.as_deref().is_some_and(assignable) {
                return Err(());
            }
        }
        let rest = &words[assignments..];
        if rest
            .split_first()
            .is_some_and(|(program, args)| test_reads_a_name(program, args, self.assigned))
        {
            return Err(());
        }
        // A substitution prints only revisions when its one command does.
        if let (Some(substitution), Some((program, args))) =
            (&mut self.substitution, rest.split_first())
        {
            substitution.commands += 1;
            substitution.revision = revision_command(program, args);
        }
        match rest.split_first() {
            // A bare redirect or an empty command proves nothing.
            None if assignments == 0 => Err(()),
            None => {
                self.assigned = true;
                self.plain_assignment = true;
                Ok(())
            }
            // Assignments before a program reach its environment.
            Some(_) if assignments > 0 => Err(()),
            Some((program, args)) if self.build && build_read(program, args) => Ok(()),
            Some((program, args)) => read_only_program(program, args),
        }
    }

    fn nest(&mut self) -> Proof<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(())
        } else {
            Ok(())
        }
    }

    fn token(&mut self) -> Proof<Token> {
        if let Some(token) = self.pending.take() {
            return Ok(token);
        }
        loop {
            match self.peek_char() {
                Some(' ' | '\t') => self.at += 1,
                Some('\\') if self.chars.get(self.at + 1) == Some(&'\n') => self.at += 2,
                _ => break,
            }
        }
        let Some(c) = self.peek_char() else {
            return Ok(Token::End);
        };
        match c {
            '\n' => {
                self.at += 1;
                Ok(Token::Newline)
            }
            // A comment could hide text from this reader; refuse it.
            '#' | '`' => Err(()),
            '(' => {
                self.at += 1;
                // `((` is arithmetic, which can assign variables and run code. Bash
                // removes a line continuation before it reads `((`.
                if !self.build || self.paren_follows() {
                    return Err(());
                }
                Ok(Token::Open)
            }
            ')' => {
                self.at += 1;
                Ok(Token::Close)
            }
            ';' => {
                self.at += 1;
                if self.peek_char() == Some(';') {
                    return Err(());
                }
                self.and_separator = false;
                Ok(Token::Next)
            }
            '&' => {
                self.at += 1;
                if self.take_if('&') {
                    self.and_separator = true;
                    Ok(Token::Next)
                } else if self.take_if('>') {
                    self.take_if('>');
                    Ok(Token::Redirect(Redirect::Write))
                } else {
                    // A background job.
                    Err(())
                }
            }
            '|' => {
                self.at += 1;
                if self.take_if('|') {
                    self.and_separator = false;
                    Ok(Token::Next)
                } else {
                    self.take_if('&');
                    Ok(Token::Pipe)
                }
            }
            '<' if self.chars.get(self.at + 1) == Some(&'(') => self.process_substitution(),
            '<' | '>' => self.redirect(),
            _ => {
                let word = self.word()?;
                if matches!(self.peek_char(), Some('<' | '>')) {
                    // Only a plain descriptor number may lead a redirect.
                    // `{name}>` assigns a variable.
                    if word.plain && word.literal() && word.text.bytes().all(|b| b.is_ascii_digit())
                    {
                        return self.redirect();
                    }
                    return Err(());
                }
                Ok(Token::Word(word))
            }
        }
    }

    /// `<(LIST)`, a word that names a pipe the commands of `LIST` write to. The same
    /// rules apply to those commands. `>(…)` is refused: its commands read what the
    /// outer command writes.
    fn process_substitution(&mut self) -> Proof<Token> {
        self.at += 2;
        // `<((` would start a subshell or arithmetic inside. Bash removes a line
        // continuation before it reads the second `(`.
        if self.paren_follows() {
            return Err(());
        }
        self.nest()?;
        let pending = self.pending.take();
        self.list(Stop::Close)?;
        self.pending = pending;
        self.depth -= 1;
        // Text joined to the `)` would make one word with the pipe's name.
        if self
            .peek_char()
            .is_some_and(|c| !matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|' | ')'))
        {
            return Err(());
        }
        Ok(Token::Word(Word {
            text: "<(…)".into(),
            dollar: true,
            unquoted_dollar: true,
            ..Word::default()
        }))
    }

    fn redirect(&mut self) -> Proof<Token> {
        let kind = match self.take_char() {
            Some('>') => {
                if self.take_if('&') {
                    Redirect::Duplicate
                } else if self.take_if('(') {
                    // Process substitution.
                    return Err(());
                } else {
                    let _ = self.take_if('>') || self.take_if('|');
                    Redirect::Write
                }
            }
            Some('<') => {
                if self.take_if('<') {
                    if !self.take_if('<') {
                        // A here-document.
                        return Err(());
                    }
                    Redirect::HereString
                } else if self.take_if('>') {
                    // `<>` opens the file for writing too.
                    Redirect::Write
                } else if self.take_if('(') {
                    return Err(());
                } else {
                    self.take_if('&');
                    Redirect::Read
                }
            }
            _ => return Err(()),
        };
        Ok(Token::Redirect(kind))
    }

    fn word(&mut self) -> Proof<Word> {
        let mut word = Word {
            plain: true,
            ..Word::default()
        };
        let mut started = false;
        while let Some(c) = self.peek_char() {
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' | ')' => break,
                '(' | '`' => return Err(()),
                '\\' => {
                    self.at += 1;
                    match self.take_char() {
                        None => return Err(()),
                        Some('\n') => {}
                        Some(escaped) => {
                            word.plain = false;
                            word.text.push(escaped);
                        }
                    }
                }
                '\'' => {
                    self.at += 1;
                    word.plain = false;
                    loop {
                        match self.take_char() {
                            None => return Err(()),
                            Some('\'') => break,
                            Some(inside) => word.text.push(inside),
                        }
                    }
                }
                '"' => {
                    self.at += 1;
                    word.plain = false;
                    self.double_quoted(&mut word)?;
                }
                '$' => {
                    self.at += 1;
                    word.unquoted_dollar = true;
                    self.dollar(&mut word)?;
                }
                '*' | '?' | '[' | '{' | '}' => {
                    self.at += 1;
                    word.glob = true;
                    word.text.push(c);
                }
                '~' => {
                    self.at += 1;
                    word.tilde |= !started;
                    word.text.push(c);
                }
                '=' => {
                    self.at += 1;
                    if word.plain
                        && word.assignment.is_none()
                        && !word.dollar
                        && !word.glob
                        && !word.tilde
                        && name(word.text.strip_suffix('+').unwrap_or(&word.text))
                    {
                        word.assignment = Some(word.text.trim_end_matches('+').to_owned());
                    }
                    word.text.push('=');
                }
                other => {
                    self.at += 1;
                    word.text.push(other);
                }
            }
            started = true;
        }
        if !started {
            return Err(());
        }
        Ok(word)
    }

    fn double_quoted(&mut self, word: &mut Word) -> Proof<()> {
        loop {
            match self.take_char() {
                None | Some('`') => return Err(()),
                Some('"') => return Ok(()),
                Some('\\') => match self.peek_char() {
                    Some('\n') => self.at += 1,
                    Some(escaped @ ('"' | '\\' | '$' | '`')) => {
                        self.at += 1;
                        word.text.push(escaped);
                    }
                    _ => word.text.push('\\'),
                },
                Some('$') => self.dollar(word)?,
                Some(inside) => word.text.push(inside),
            }
        }
    }

    /// The text after a `$`. Only plain expansions and substitutions pass.
    fn dollar(&mut self, word: &mut Word) -> Proof<()> {
        word.dollar = true;
        word.text.push('$');
        // Bash removes a line continuation before it reads `$[` or `${`.
        if self.peek_char() == Some('\\') && self.chars.get(self.at + 1) == Some(&'\n') {
            return Err(());
        }
        match self.peek_char() {
            Some('(') => {
                self.at += 1;
                // Arithmetic can assign variables and run code. Bash removes a line
                // continuation before it reads `$((`.
                if self.paren_follows() {
                    return Err(());
                }
                self.nest()?;
                let pending = self.pending.take();
                let outer = self.substitution.replace(Substitution::default());
                let listed = self.list(Stop::Close);
                let inner = std::mem::replace(&mut self.substitution, outer);
                listed?;
                self.pending = pending;
                self.depth -= 1;
                word.revision = inner.is_some_and(|inner| inner.commands == 1 && inner.revision);
                word.text.push_str("(…)");
                Ok(())
            }
            Some('{') => {
                self.at += 1;
                let mut inner = String::new();
                loop {
                    match self.take_char() {
                        Some('}') => break,
                        Some(c) => inner.push(c),
                        None => return Err(()),
                    }
                }
                // `${x:=y}` and the like can assign; only a bare name passes.
                if name(&inner) || special_parameter(&inner) {
                    word.text.push_str(&inner);
                    Ok(())
                } else {
                    Err(())
                }
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                while let Some(c) = self.peek_char() {
                    if !(c.is_ascii_alphanumeric() || c == '_') {
                        break;
                    }
                    self.at += 1;
                    word.text.push(c);
                }
                Ok(())
            }
            Some(c) if special_parameter(&c.to_string()) => {
                self.at += 1;
                word.text.push(c);
                Ok(())
            }
            // `$[…]` is the old bash arithmetic form, which can run code that a
            // variable holds.
            Some('[') => Err(()),
            // `$'…'` and `$"…"` decode text in ways this reader does not.
            Some('\'' | '"') => Err(()),
            _ => Ok(()),
        }
    }
}

fn name(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(|c: char| c.is_ascii_digit())
        && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn special_parameter(text: &str) -> bool {
    matches!(text, "?" | "#" | "@" | "*" | "$" | "!" | "-")
        || (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
}

/// A name the line may assign: lower case, and not special to a shell.
/// Upper-case names include `PATH`, `IFS`, `CDPATH` and the Git variables.
fn assignable(text: &str) -> bool {
    name(text)
        && text
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        && !SPECIAL_NAMES.contains(&text)
}

fn safe_redirect(kind: Redirect, target: &Word) -> bool {
    let discard = target.literal() && DISCARDS.contains(&target.text.as_str());
    match kind {
        // Bash opens these paths as a network connection. A target with an expansion is
        // refused, because its value is not known here and can name such a path. A
        // process substitution names a pipe, and its commands pass the same proof.
        Redirect::Read => {
            (target.literal() && !crate::shell::network_device(&target.text))
                || process_pipe(target)
        }
        // A here-string opens no file, so its value may hold an expansion.
        Redirect::HereString => !crate::shell::network_device(&target.text),
        Redirect::Write => discard,
        Redirect::Duplicate => {
            discard
                || (target.literal()
                    && (target.text == "-"
                        || (!target.text.is_empty()
                            && target.text.bytes().all(|b| b.is_ascii_digit()))))
        }
    }
}

/// Whether `word` is one `<(LIST)` word, as [`Parser::process_substitution`] reads it.
fn process_pipe(word: &Word) -> bool {
    word.dollar && !word.glob && !word.tilde && word.text == "<(…)"
}

/// Whether `test` or `[` may read a variable name: `test -v NAME` evaluates the array
/// subscript in `NAME`, which can run code. So a `-v` operand must be a literal name. When
/// the line has assigned a variable, any word with an expansion may become `-v` or its
/// operand.
fn test_reads_a_name(program: &Word, args: &[Word], assigned: bool) -> bool {
    if program.dollar || !matches!(program.text.as_str(), "test" | "[") {
        return false;
    }
    // An expanded word can become `-v` or its operand.
    let words: Vec<crate::shell::TestWord> = args
        .iter()
        .map(|word| crate::shell::TestWord {
            text: &word.text,
            literal: word.literal(),
            splits: word.unquoted_dollar || word.glob || word.tilde,
        })
        .collect();
    if crate::shell::test_expansion_may_read_a_name(&program.text, &words) {
        return true;
    }
    args.iter().enumerate().any(|(at, word)| {
        (word.literal()
            && word.text == "-v"
            && !args
                .get(at + 1)
                .is_some_and(|next| next.literal() && name(&next.text)))
            || (assigned && word.dollar)
    })
}

/// `which` with literal words, `env` with no word but `-0` or `--null`, `sleep` with one
/// or more literal durations, or a `jq` read form with a file glob. None of them writes or
/// runs another program.
fn build_read(program: &Word, args: &[Word]) -> bool {
    if !(program.plain && program.literal()) {
        return false;
    }
    match program.text.as_str() {
        "which" => args.iter().all(Word::literal),
        "jq" => jq_with_file_glob(args),
        "sleep" => {
            !args.is_empty()
                && args
                    .iter()
                    .all(|word| word.plain && word.literal() && duration(&word.text))
        }
        "env" => args
            .iter()
            .all(|word| word.literal() && matches!(word.text.as_str(), "-0" | "--null")),
        _ => false,
    }
}

/// A `jq` read form whose file operands may be globs, such as `jq .step output/*.json`.
/// Each glob has a literal folder before its first wildcard or brace that does not start
/// with `-`, so every word it becomes is a file name, not an option.
fn jq_with_file_glob(args: &[Word]) -> bool {
    let file_glob = |word: &Word| {
        let prefix = word
            .text
            .split(['*', '?', '[', '{', '}'])
            .next()
            .unwrap_or_default();
        word.glob && !word.dollar && !word.tilde && prefix.contains('/') && !prefix.starts_with('-')
    };
    let texts: Option<Vec<&str>> = args
        .iter()
        .map(|word| (word.literal() || file_glob(word)).then_some(word.text.as_str()))
        .collect();
    args.iter().any(|word| word.glob) && texts.is_some_and(|texts| reads_only("jq", &texts))
}

/// A plain number of seconds with an optional `s`, `m`, `h` or `d` suffix, such as `5`,
/// `0.5` or `1m`. `inf` and other forms are refused.
fn duration(text: &str) -> bool {
    let number = text.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(text);
    let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
    !whole.is_empty()
        && whole.len() <= 9
        && whole.bytes().all(|b| b.is_ascii_digit())
        && !fraction.is_empty()
        && fraction.len() <= 9
        && fraction.bytes().all(|b| b.is_ascii_digit())
}

/// `git rev-parse` with literal words that prints only revisions.
fn revision_command(program: &Word, args: &[Word]) -> bool {
    program.keyword("git")
        && literal_texts(args).is_some_and(|texts| crate::shell::git_names_revision(&texts))
}

/// The texts of `words`, when each one is literal.
fn literal_texts(words: &[Word]) -> Option<Vec<&str>> {
    words
        .iter()
        .map(|word| word.literal().then_some(word.text.as_str()))
        .collect()
}

/// `git` with a read-only command ([`crate::shell::git_reads`]). Each word is literal, or a
/// substitution that prints only revisions, such as `$(git rev-parse HEAD)`. Such output never
/// holds an option, so the command still only reads.
fn git_read(args: &[Word]) -> Proof<()> {
    let texts: Option<Vec<&str>> = args
        .iter()
        .map(|word| {
            if word.literal() {
                Some(word.text.as_str())
            } else {
                word.revision_only().then_some("HEAD")
            }
        })
        .collect();
    if args.first().is_some_and(Word::literal)
        && texts.is_some_and(|texts| crate::shell::git_reads(&texts))
    {
        Ok(())
    } else {
        Err(())
    }
}

fn read_only_program(program: &Word, args: &[Word]) -> Proof<()> {
    if program.keyword("git") {
        return git_read(args);
    }
    let literal = program.plain && !program.dollar && !program.tilde;
    let glob_free = !program.glob || program.text == "[";
    let name = program.text.as_str();
    if !(literal && glob_free && (READ_ONLY.contains(&name) || READ_ONLY_FORMS.contains(&name))) {
        return Err(());
    }
    // `rg` names a program only through an option, so its words before a literal `--` must
    // be literal and pass the read form. The words after `--` are files, and may expand.
    if name == "rg" {
        let end = args
            .iter()
            .position(|word| word.literal() && word.plain && word.text == "--")
            .unwrap_or(args.len());
        let texts: Option<Vec<&str>> = args[..end]
            .iter()
            .map(|word| word.literal().then_some(word.text.as_str()))
            .collect();
        return if texts.is_some_and(|texts| reads_only("rg", &texts)) {
            Ok(())
        } else {
            Err(())
        };
    }
    // `date` and `sed` only read in some forms, which need literal arguments.
    if READ_ONLY_FORMS.contains(&name) {
        let texts: Option<Vec<&str>> = args
            .iter()
            .map(|word| word.literal().then_some(word.text.as_str()))
            .collect();
        return if texts.is_some_and(|texts| reads_only(name, &texts)) {
            Ok(())
        } else {
            Err(())
        };
    }
    // `printf -v NAME` assigns a variable, which may be `PATH`.
    if program.text == "printf" {
        let Some(first) = args.first() else {
            return Err(());
        };
        if !first.literal() || (first.text.starts_with('-') && first.text != "--") {
            return Err(());
        }
        // `%n` stores a count in the variable that an argument names.
        if args
            .iter()
            .find(|word| word.text != "--")
            .is_some_and(|format| crate::shell::printf_format_stores_a_count(&format.text))
        {
            return Err(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::proven;

    #[test]
    fn accepts_the_example_inspection() {
        assert!(proven(
            "ls .adlc/changes/ | head; f=$(ls -d .adlc/changes/*/spec.md | grep -v T-sample | head -3); for x in $f; do grep -n -A3 \"### Checks\" $x; done"
        ));
    }

    #[test]
    fn refuses_forms_that_read_a_value_as_arithmetic() {
        for command in [
            "v='a[$(touch p)]'; echo $[v]",
            "echo $[ v ]",
            "echo \"$[1+v]\"",
            "x=$[v]",
            "echo $\\\n[v]",
            "echo $\\\n{v}",
            "echo ${a[v]}",
            "echo ${x:v}",
            "echo ${!v}",
            "test -v a[v]",
            "test -v \"$n\"",
            "[ -v $1 ]",
            "o=-v; test $o x",
            "for o in -v; do test $o x; done",
        ] {
            assert!(!proven(command), "{command}");
        }
        for command in ["test -v x", "[ -v x ]", "test -n \"$x\"", "[ \"$x\" = y ]"] {
            assert!(proven(command), "{command}");
        }
    }

    #[test]
    fn accepts_supported_forms() {
        for command in [
            "echo \"$(pwd)\"",
            "n=$(ls | wc -l); echo $n",
            "for x in a b\ndo\n  cat $x 2>/dev/null\ndone",
            "grep -n x $(ls src) 2>&1 | head",
            "cat \"${f}\" < input.txt",
            "for x in $(ls); do for y in $(ls $x); do wc -l $y; done; done",
            "a=1 b=$(echo x)",
            "test -f \"$(pwd)/a\" && echo yes || echo no",
            "printf '%s\\n' $(ls)",
            "[ -n \"$(ls)\" ] && echo some",
            "diff <(ls src) <(ls tests)",
            "cat < <(ls src) | head",
            "for x in <(ls); do cat $x; done",
            "echo \"$(diff <(ls a) <(ls b))\"",
            "awk -F: 'NR>1 {print $1}' a.txt | head",
            "cat < input.txt",
            "wc -l < 'a b.txt'",
            "grep x <<< \"$v\"",
            "cat <<< $x",
            "head -1 <<< \"${v}\"",
        ] {
            assert!(proven(command), "should be proven read-only: {command}");
        }
    }

    #[test]
    fn refuses_writers_and_unknown_forms() {
        for command in [
            "f=$(rm -rf src)",
            "f=$(ls > out.txt)",
            "for x in $(ls); do cp $x /tmp; done",
            "for x in a; do cat $x; done > out.txt",
            "echo $(ls) >> notes.md",
            "cat a >&out.txt",
            "x=$(ls); $x",
            "PATH=$(pwd); ls",
            "IFS=x; ls",
            "path=$(pwd); ls",
            "cdpath=/tmp",
            "x=1 ls",
            "printf -v PATH %s /tmp",
            "printf $(echo -v) PATH x",
            "echo $((x=1))",
            "echo $(\\\n(x=1))",
            "echo $[x]",
            "echo ${x:=1}",
            "echo `ls`",
            "echo $'\\x41'",
            "ls & cat a",
            "(ls)",
            "cat <(rm -rf src)",
            "cat <(ls > out.txt)",
            "ls | tee >(cat)",
            "cat <(ls)x",
            "cat x<(ls)",
            "cat 0<(ls)",
            "cat <((ls))",
            "cat <(\\\n(ls))",
            "cat <(ls",
            "cat <(echo $(adlc-next approve))",
            "cat <<EOF\nx\nEOF",
            "ls {fd}>/dev/null",
            "ls # comment",
            "for x; do ls; done",
            "for PATH in a; do ls; done",
            "f=$(ls",
            "echo $(adlc-next approve)",
            "sh -c \"$(cat a)\"",
            "find . -delete $(ls)",
            "./ls $(pwd)",
            "\"ls\"x $(pwd)",
            "cat < \"$f\"",
            "cat < $f",
            "cat < \"${dev}\"",
            "d=/dev/tcp/example.invalid/80; cat < $d",
            "cat < \"$(echo /dev/tcp/example.invalid/80)\"",
            "cat < ~/a.txt",
            "cat < a*.txt",
            "cat < /dev/tcp/example.invalid/80",
            "",
        ] {
            assert!(!proven(command), "should be refused: {command}");
        }
    }

    #[test]
    fn read_forms_need_literal_reading_arguments() {
        for command in [
            "date -u +%s",
            "echo \"$(date +%F)\"",
            "sed -n 1,5p docs/a.md",
            "cut -c1-3 a.txt",
        ] {
            assert!(proven(command), "{command}");
        }
        for command in [
            "date -s $(cat t)",
            "date $(cat t)",
            "sed -n $(cat r) a.txt",
            "sed -n 1,5p $(ls docs | head -1)",
            "sed -i s/a/b/ $(ls)",
            "sed -n 1w$(cat f) a",
        ] {
            assert!(!proven(command), "{command}");
        }
    }

    #[test]
    fn notes_assignments_and_loops() {
        use super::proven_without_assignments;
        // A `for` loop assigns only its own variable, so planning accepts it.
        for command in [
            "echo \"$(pwd)\"",
            "grep -n x $(ls src) | head",
            "for x in a b; do cat $x; done",
            "for f in $(ls src); do rg -n foo -- $f; done",
        ] {
            assert!(proven_without_assignments(command), "{command}");
        }
        for command in ["n=$(ls | wc -l); echo $n", "echo $(x=1)", "touch a"] {
            assert!(!proven_without_assignments(command), "{command}");
        }
    }

    #[test]
    fn build_forms_need_the_build_proof() {
        use super::{proven_in_build, proven_in_build_without_assignments};
        for command in [
            "which cargo",
            "which -a jq python3 2>/dev/null",
            "env",
            "env | grep -i proxy",
            "env -0 | head -c 100",
            "(ls; cat a)",
            "(ls src && wc -l a) | head",
            "( cat a; ( echo x ) )",
            "which cargo; env | grep PATH; (ls)",
        ] {
            assert!(proven_in_build(command), "{command}");
            assert!(proven_in_build_without_assignments(command), "{command}");
            assert!(!proven(command), "{command}");
        }
        for command in [
            "env cargo test",
            "env -i ls",
            "env A=1",
            "env -u HOME",
            "env -S 'ls'",
            "env $(echo ls)",
            "which $(echo x)",
            "(echo x > src/a.rs)",
            "(ls) > out.txt",
            "(cd src && ls)",
            "(rm a)",
            "((x=1))",
            "(\\\n(ls))",
            "(\\\n\\\n(ls ,x=1))",
            "ls='a[$(touch p)]'; (\\\n(ls))",
            "ls='a[$(touch p)]'; cat $(\\\n(ls))",
            "ls='a[$(touch p)]'; echo $[ls]",
            "(ls",
            "ls)",
            "(ls)x",
            "ls (x)",
            "(ls) &",
            "(adlc-next approve)",
            "command -v cargo",
        ] {
            assert!(!proven_in_build(command), "{command}");
        }
        assert!(proven_in_build("(x=1; echo $x)"));
        assert!(!proven_in_build_without_assignments("(x=1; echo $x)"));
    }

    #[test]
    fn negated_conditions_and_discards_after_done_need_the_build_proof() {
        use super::proven_in_build;
        for command in [
            "while ! test -s out.log; do sleep 1; done; cat out.log",
            "until [ -s out.log ]; do sleep 1; done 2>/dev/null; cat out.log",
            "while ! [ -s a ]; do sleep 1; done 2>&1 | head",
            "! grep -q x a",
            "jq -r .x out/*.json",
            "jq . out/{a,b}.json",
        ] {
            assert!(proven_in_build(command), "{command}");
            assert!(!proven(command), "{command}");
        }
        for command in [
            "! ! ls",
            "ls | ! cat",
            "while ! touch a; do sleep 1; done",
            "until test -s a; do sleep 1; done > a",
            "until test -s a; do sleep 1; done 2> e",
            "until test -s a; do sleep 1; done x",
            "jq . *.json",
            "jq . -*/a.json",
            "jq . {-i,a}/x",
            "jq -i . out/*.json",
            "jq .[] out/a.json",
            "jq . ~/out/*.json",
        ] {
            assert!(!proven_in_build(command), "{command}");
        }
    }

    #[test]
    fn wait_loops_need_the_build_proof() {
        use super::{proven_and_list, proven_in_build, proven_in_build_without_assignments};
        for command in [
            "until test -s out.log; do sleep 5; done; cat out.log",
            "until [ -s out.log ]; do sleep 5; done; cat out.log",
            "while [ ! -s out.log ]; do echo waiting; sleep 0.5; done",
            "while true; do sleep 1m; done",
            "until test -s a\ndo\nsleep 2s\ndone\ncat a",
            "until test -s a && test -s b; do sleep 1 2; done | head",
            "while test -e lock; do until test -s a; do sleep 1; done; done",
            "until [ -s \"$(ls out)\" ]; do sleep 1; done",
            "while test -e lock\ndo sleep 1; done",
            "until\ntest -s a\ndo\nsleep 1\ndone",
            "until test -s a; do sleep 1; done < /dev/null",
            "sleep 5",
        ] {
            assert!(proven_in_build(command), "{command}");
            assert!(proven_in_build_without_assignments(command), "{command}");
            assert!(!proven(command), "{command}");
        }
        for command in [
            "until test -s a; do sleep 5; done > copy.log",
            "until test -s a; do sleep 5; done 2> err.log",
            "while true; do date > now.txt; sleep 5; done",
            "until test -s a; do sleep 5; touch x; done",
            "until test -s \"$(touch a)\"; do sleep 1; done",
            "until touch a; do sleep 1; done",
            "until test -s a; do sleep 5 & done",
            "until test -s a; do sleep $n; done",
            "until test -s a; do sleep inf; done",
            "until test -s a; do sleep -1; done",
            "until test -s a; do sleep 1e3; done",
            "until test -s a; do sleep '5'; done",
            "until test -s a; do sleep; done",
            "until do sleep 1; done",
            "while\ndo sleep 1; done",
            "until\ndo sleep 1; done",
            "while\n\ndo\nsleep 1\ndone",
            "cat < $f; until test -s a; do sleep 1; done",
            "until test -s a; sleep 1; done",
            "until test -s a; do sleep 1",
            "while read l; do $l; done < cmds",
            "while :; do sh; break; done",
            "until test -s a; do adlc-next approve; done",
        ] {
            assert!(!proven_in_build(command), "{command}");
        }
        assert!(!proven_in_build_without_assignments(
            "while x=1; do sleep 1; done"
        ));
        assert!(proven_and_list(
            "until test -s a; do sleep 1; done && cat a",
            true
        ));
        assert!(!proven_and_list(
            "until test -s a; do sleep 1; done; cat a",
            true
        ));
    }

    #[test]
    fn and_lists_need_only_and_between_top_level_commands() {
        use super::proven_and_list;
        for command in [
            "for f in a b; do cat $f; done",
            "ls $x && for f in a; do cat $f; done | head",
            "for f in a; do cat $f; ls; done && echo $x",
        ] {
            assert!(proven_and_list(command, false), "{command}");
        }
        for command in [
            "for f in a; do cat $f; done; ls",
            "for f in a; do cat $f; done || ls",
            "ls $x\nls",
            "for f in a; do rm $f; done",
            "(ls) && ls $x",
        ] {
            assert!(!proven_and_list(command, false), "{command}");
        }
        assert!(proven_and_list("(ls) && ls $x", true));
    }

    #[test]
    fn refuses_deep_nesting() {
        let mut command = "ls".to_owned();
        for _ in 0..9 {
            command = format!("echo $({command})");
        }
        assert!(!proven(&command));
        let mut command = "ls".to_owned();
        for _ in 0..7 {
            command = format!("echo $({command})");
        }
        assert!(proven(&command));
    }
}
