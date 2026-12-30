//! Denial of commands that could sign or reach the signing key.

use super::*;

pub(super) struct SigningFacts {
    pub(super) names: Names,
    pub(super) markers: bool,
    pub(super) writes: std::collections::BTreeSet<String>,
    pub(super) values: ProgramValues,
}

pub(super) type ProgramValues = std::collections::BTreeMap<String, Option<Vec<String>>>;

pub(super) fn add_program_values(
    values: &mut ProgramValues,
    name: String,
    more: Option<Vec<String>>,
) {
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
pub(super) fn literal_program_values(commands: &[Command]) -> ProgramValues {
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

pub(super) fn simple_variable(word: &Word) -> Option<&str> {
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

pub(super) fn signing_file(text: &str) -> String {
    let prefix = if text.starts_with('/') { "/" } else { "" };
    let parts = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    format!("{prefix}{}", parts.join("/"))
}

pub(super) fn signing_writes(commands: &[Command]) -> std::collections::BTreeSet<String> {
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
pub(super) fn script_file_runner(name: &str, kind: CodeRunner, args: &[Word]) -> bool {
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

pub(super) fn script_operand<'a>(
    name: &str,
    kind: Option<CodeRunner>,
    args: &'a [Word],
) -> Option<&'a str> {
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
    pub(super) fn runs_written_script(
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

pub(super) fn signing_prefix_len(words: &[Word]) -> usize {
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
pub(super) fn time_prefix_len(words: &[Word]) -> usize {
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

/// An `adlc-next` shell command that names a session other than the caller's, or a line
/// the guard cannot read that names both `adlc-next` and `--session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForeignSession {
    /// The first literal `--session` value that differs from the calling session.
    Named(String),
    /// The guard cannot read the command, so it cannot tell which session it runs as.
    Unreadable,
}

#[derive(Default)]
pub(super) struct SigningRead {
    /// The calling shell session, when the guard checks a shell call for another session.
    pub(super) session: Option<String>,
    /// The foreign session that an `adlc-next` agent verb names, if any.
    pub(super) foreign_session: Option<ForeignSession>,
    pub(super) stop: bool,
    pub(super) grant: bool,
    pub(super) archive: bool,
    /// `adlc-next delegate`, whose only form signs the owner's delegation of a run signer.
    pub(super) delegate: bool,
    /// `adlc-next countersign`, whose only form signs the owner's countersignature of a
    /// run's certificate.
    pub(super) countersign: bool,
    /// `adlc-next repin`, whose forms accept or sign the owner's re-pin of a run's routes.
    pub(super) repin: bool,
    pub(super) reopen: bool,
    pub(super) remote_answer: bool,
    pub(super) update: bool,
    pub(super) completion: bool,
    pub(super) mcp: bool,
    /// `adlc-next serve`, the request interface of harness plugins.
    pub(super) serve: bool,
    pub(super) hook: bool,
    /// A script or a renamed program is given a Claude Code hook event, as the adapter's hook is.
    pub(super) hook_copy: bool,
    /// The program name is not literal, and an argument names a reserved `adlc-next` verb.
    pub(super) unread_program: bool,
    /// The text is a shell command, not message or page text. Only then do the rules for an
    /// unread program name and for hook copies apply.
    pub(super) shell: bool,
    pub(super) variable_verb: bool,
    /// The `adlc-next` verb, or a global option value before it, is not literal.
    pub(super) unknown_verb: bool,
    pub(super) parse_error: bool,
    pub(super) hidden_code: bool,
    pub(super) too_deep: bool,
    pub(super) program_config: bool,
}

pub(crate) fn signing_denial(command: &str) -> Option<SigningDenial> {
    signing_denial_as(command, true)
}

/// `shell` is false for message and page text, which the signing scan reads as if it were shell.
pub(super) fn signing_denial_as(command: &str, shell: bool) -> Option<SigningDenial> {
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
        } else if state.delegate {
            SigningDenial::DelegateVerb
        } else if state.countersign {
            SigningDenial::CountersignVerb
        } else if state.repin {
            SigningDenial::RepinVerb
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
pub(super) fn signing_read(command: &str, shell: bool) -> (bool, SigningRead) {
    signing_read_with(command, shell, None)
}

/// The session that a shell line's `adlc-next` agent verb names, when it is not `session`,
/// or an unreadable line that names both `adlc-next` and `--session`.
pub(crate) fn foreign_session(command: &str, session: &str) -> Option<ForeignSession> {
    let (_, state) = signing_read_with(command, true, Some(session));
    if let Some(found) = state.foreign_session {
        return Some(found);
    }
    if tokenise(command).and_then(split_commands).is_err()
        && command.to_ascii_lowercase().contains("adlc-next")
        && command.contains("--session")
    {
        return Some(ForeignSession::Unreadable);
    }
    None
}

/// The `--session` value of an agent verb in `args` that differs from `state.session`.
fn foreign_agent_session(session: &Option<String>, args: &[Word]) -> Option<ForeignSession> {
    let session = session.as_deref()?;
    let mut verb = args;
    let mut foreign = None;
    while let [flag, value, more @ ..] = verb {
        match flag.literal() {
            Ok("--session") => {
                if let Ok(value) = value.literal()
                    && value != session
                    && foreign.is_none()
                {
                    foreign = Some(ForeignSession::Named(value.to_string()));
                }
            }
            Ok("--run") => {}
            _ => break,
        }
        verb = more;
    }
    let agent_verb = verb
        .first()
        .and_then(|word| word.literal().ok())
        .is_some_and(|verb| AGENT_VERBS.contains(&verb));
    if agent_verb { foreign } else { None }
}

/// [`signing_read`], with the calling session for a shell call.
fn signing_read_with(command: &str, shell: bool, session: Option<&str>) -> (bool, SigningRead) {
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
            session: state.session.clone(),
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
        if state.foreign_session.is_none() {
            state.foreign_session = inner.foreign_session.take();
        }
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
            // reserved verb or a hook event in any argument may reach ADLC (contract §8).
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
                if let Some(foreign) = foreign_agent_session(&state.session, args) {
                    state.foreign_session = Some(foreign);
                    return true;
                }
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
                // Only a person delegates a run's signer key, in a terminal (contract §7.1).
                if verb.first().is_some_and(|word| word.text == "delegate") {
                    state.delegate = true;
                    return true;
                }
                // Only a person countersigns a run's certificate, in a terminal (contract
                // §7.1).
                if verb.first().is_some_and(|word| word.text == "countersign") {
                    state.countersign = true;
                    return true;
                }
                // Only the owner re-pins a run's routes, in a terminal (contract §8,
                // "Re-pinning a run's routes").
                if verb.first().is_some_and(|word| word.text == "repin") {
                    state.repin = true;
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
                // `__forward mcp` is the verb that a newer build runs on a kept copy to pass an MCP
                // call: it takes any session's request from stdin, so it is no agent verb either.
                if verb
                    .first()
                    .is_some_and(|word| word.text == "mcp" || word.text == "__forward")
                {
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
                // The guard lets an update pass; the flag keeps an update out of the
                // denial for an unreadable verb. The help form exits above.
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
                            .map(|word| crate::quote::shell_quote(&word.text))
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
                // `cargo install` of ADLC replaces an installed adlc-next.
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
            // A package manager can install ADLC's npm package in place of ADLC.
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
        session: session.map(str::to_owned),
        ..SigningRead::default()
    };
    let reserved = reserved(command, 0, &mut state, None, false);
    (reserved, state)
}

pub(crate) fn names_eval_variable(command: &str) -> bool {
    names_variable(command, "ADLC_NEXT_EVAL")
}

/// Whether a command names `ADLC_NEXT_GRANT`. Only the process that starts ADLC sets
/// a launch grant (contract §12, "Run grants").
pub(crate) fn names_grant_variable(command: &str) -> bool {
    names_variable(command, "ADLC_NEXT_GRANT")
}

/// Variables that name a file or a program that ADLC reads, runs or replaces: the
/// list of repositories, the personal settings and the `gh` executable. Only the process
/// that starts ADLC sets them (contract §8, "Launch paths").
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

pub(super) fn names_variable(command: &str, variable: &str) -> bool {
    let names = |s: &str| s.to_ascii_uppercase().contains(variable);
    names(command)
        || tokenise(command).is_ok_and(|tokens| {
            tokens
                .iter()
                .any(|token| matches!(token, Token::Word(word) if word.literal().is_ok_and(&names)))
        })
}

pub(super) fn signing_git(args: &[Word]) -> bool {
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
pub(super) const GIT_VALUED_GLOBALS: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
];

/// The shell commands that `git rebase -x`/`--exec` runs after each commit.
pub(super) fn git_rebase_exec(args: &[Word]) -> Vec<Word> {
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
pub(super) fn joined_word(words: &[Word]) -> Option<Word> {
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
pub(super) fn ssh_codes(args: &[Word]) -> (Vec<Word>, &[Word]) {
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
pub(super) fn su_codes(args: &[Word]) -> Vec<Word> {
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
pub(super) fn shell_words(args: &[Word]) -> Vec<Word> {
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
pub(super) struct RunuserParts {
    pub(super) codes: Vec<Word>,
    pub(super) operands: Vec<Word>,
    pub(super) user_mode: bool,
}

pub(super) fn runuser_parts(args: &[Word]) -> RunuserParts {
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
pub(super) fn sg_command(args: &[Word]) -> Option<Word> {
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
pub(super) fn program_config(args: &[Word], state: &mut SigningRead) -> bool {
    let found = git_program_config_write(args);
    state.program_config |= found;
    found
}

/// A persistent `git config` write that can store a program key (`program_config_key`).
///
/// Unset and remove forms cannot introduce a value, so they stay allowed. Reads stay
/// allowed. Edit forms are refused, because the guard cannot read what the editor
/// writes. `-c`, `--config-env` and `GIT_CONFIG_*` last for one git process only, and
/// ADLC's trusted git never inherits them, so they are not persistent writes.
pub(super) fn git_program_config_write(args: &[Word]) -> bool {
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

/// A git config key that names a program that git or ADLC's signer runs later.
///
/// Git compares section and key names without case. The subsection keeps its case in
/// git, but the guard compares it without case too, which refuses more.
pub(super) fn program_config_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "core.sshcommand"
        || key == "gpg.ssh.defaultkeycommand"
        || key.starts_with("gpg.") && key.ends_with(".program")
        || key.starts_with("credential.") && key.ends_with(".helper")
}

pub(super) fn signing_config_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["alias.", "include.", "includeif."]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

pub(super) fn signing_refspec(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.split_once(':').is_some_and(|(_, destination)| {
        destination.contains("refs/adlc/")
            || destination
                .split_once('*')
                .is_some_and(|(prefix, _)| "refs/adlc/".starts_with(prefix))
    })
}

pub(super) fn short_flag(text: &str, flag: char) -> bool {
    text.starts_with('-') && !text.starts_with("--") && text[1..].contains(flag)
}

pub(super) fn env_split_codes(args: &[Word]) -> Vec<Word> {
    wrapper_options("env", args, false).code
}

/// util-linux script permutes options past its output-file operand. Keep the
/// BSD wrapped-program reading separate from this code-option scan.
pub(super) fn script_codes(args: &[Word]) -> Vec<Word> {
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
pub(super) fn wrapped_program<'a>(name: &str, args: &'a [Word]) -> &'a [Word] {
    wrapped_program_reading(name, args, false)
}

pub(super) fn wrapped_program_reading<'a>(
    name: &str,
    args: &'a [Word],
    script_t_value: bool,
) -> &'a [Word] {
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

pub(super) fn wrapper_valued_options(name: &str) -> &'static [&'static str] {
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
pub(super) struct WrapperOptions {
    pub(super) used: usize,
    pub(super) code: Vec<Word>,
    pub(super) invalid_timeout: bool,
}

pub(super) fn wrapper_options(name: &str, args: &[Word], script_t_value: bool) -> WrapperOptions {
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
