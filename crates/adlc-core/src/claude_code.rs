//! `adlc-next hook <event>`: Claude Code runs each hook as a shell command with one JSON
//! object on stdin (contract 7.3 and 8). The core maps the event to its own requests and
//! prints Claude Code's hook output. The adapter files only install the hooks.

use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

/// The events of `adlc-next hook`, with the Claude Code event that each one handles.
pub const EVENTS: &[(&str, &str)] = &[
    ("session-start", "SessionStart"),
    ("pre-tool-use", "PreToolUse"),
    ("stop", "Stop"),
];

/// The value of `ADLC_NEXT_HARNESS` that the `session-start` hook sets.
pub const HARNESS: &str = "claude-code";
/// Names the harness for the command line. The `session-start` hook writes it.
pub const HARNESS_ENV: &str = "ADLC_NEXT_HARNESS";
/// The Claude Code session id. The command line uses it when `--session` is absent.
pub const SESSION_ENV: &str = "ADLC_NEXT_SESSION";
/// The model of the Claude Code session, when Claude Code reports it.
pub const MODEL_ENV: &str = "ADLC_NEXT_HARNESS_MODEL";
/// The built-in Claude Code subagent type.
pub const DEFAULT_AGENT: &str = "general-purpose";

/// The capabilities that the command line reports at `start` under Claude Code.
pub fn capabilities() -> Value {
    json!({
        "toolHook": true,
        "subagents": true,
        // Claude Code picks a model family per subagent, not an exact gateway model.
        "modelPerDispatch": false,
        "turnEnded": true,
        "questions": false,
        "notifications": false,
        "commandExpansion": false,
        "approvalPrompt": false,
        "approvalPage": false,
        "confirmPrompt": false,
        "usage": false,
        "judgeDispatch": false,
    })
}

/// The `harness` report of Claude Code. `model` is the session model, if known.
pub fn harness_report(model: Option<&str>) -> Value {
    let mut report = json!({
        "modelNaming": "gateway",
        "agents": [DEFAULT_AGENT],
        "defaultAgent": DEFAULT_AGENT,
    });
    if let Some(model) = model.filter(|m| !m.is_empty() && !m.chars().any(char::is_whitespace)) {
        report["sessionModel"] = json!(model);
    }
    report
}

/// The Claude Code facts that the `session-start` hook left in the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliHarness {
    pub session: Option<String>,
    pub model: Option<String>,
}

/// Reads the environment of a command line call. `Ok(None)` means no harness is named.
pub fn cli_harness(get: impl Fn(&str) -> Option<String>) -> Result<Option<CliHarness>, String> {
    match get(HARNESS_ENV).as_deref() {
        None | Some("") => Ok(None),
        Some(HARNESS) => {
            let text = |name| get(name).filter(|v: &String| !v.trim().is_empty());
            Ok(Some(CliHarness {
                session: text(SESSION_ENV),
                model: text(MODEL_ENV),
            }))
        }
        Some(other) => Err(format!(
            "{HARNESS_ENV} is `{other}`, but the only harness name is `{HARNESS}`. Unset {HARNESS_ENV}, or set it to `{HARNESS}`."
        )),
    }
}

/// Maps a Claude Code tool call to the tool names and argument names that the guard reads.
/// A tool without a mapping keeps its name and arguments, so the guard reads them by
/// argument names.
pub fn tool_call(tool: &str, input: &Value) -> (String, Value) {
    let name = match tool {
        "Read" => "read",
        "Write" => "write",
        "Edit" => "edit",
        "MultiEdit" => "multiedit",
        "NotebookEdit" => "edit",
        "Bash" => "bash",
        "Glob" => "glob",
        "Grep" => "grep",
        "LS" => "list",
        "WebFetch" => "webfetch",
        "WebSearch" => "websearch",
        "TodoWrite" => "todowrite",
        "Task" | "Agent" => "task",
        "Skill" => "skill",
        "AskUserQuestion" => "question",
        _ => return (tool.to_string(), input.clone()),
    };
    let mut args = input.clone();
    if let Some(object) = args.as_object_mut() {
        for key in ["file_path", "notebook_path"] {
            if let Some(path) = object.remove(key) {
                if object.contains_key("filePath") {
                    // Two path keys name the file twice; let the guard refuse the call.
                    object.insert("path".into(), path);
                } else {
                    object.insert("filePath".into(), path);
                }
            }
        }
    }
    (name.to_string(), args)
}

/// The verbs that the agent runs in the shell, because Claude Code has no `adlc_next` tool.
pub const AGENT_VERBS: &[&str] = &["start", "next", "done", "answer", "status", "why"];

/// The words of `command` when it is one simple command made of plain words and
/// single-quoted text only. Anything the shell could expand, redirect or chain is `None`.
fn literal_words(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            c if c.is_ascii_alphanumeric() || "_./:,@%+=-".contains(c) => {
                in_word = true;
                word.push(c);
            }
            _ => return None,
        }
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// The agent verb of a shell command that is exactly
/// `adlc-next [--session <session>] [--run <id>] <verb> …` with literal words, and the
/// `--session` values it names.
fn agent_command(command: &str) -> Option<(&'static str, Vec<String>)> {
    let words = literal_words(command)?;
    let (program, mut rest) = words.split_first()?;
    if program != "adlc-next" {
        return None;
    }
    let mut sessions = Vec::new();
    while let [flag, value, more @ ..] = rest {
        match flag.as_str() {
            "--session" => sessions.push(value.clone()),
            "--run" => {}
            _ => break,
        }
        rest = more;
    }
    let verb = rest.first()?;
    let verb = AGENT_VERBS.iter().copied().find(|known| *known == verb)?;
    Some((verb, sessions))
}

/// The agent verb of a shell command that is exactly
/// `adlc-next [--session <session>] [--run <id>] <verb> …` with literal words.
/// A `--session` value must name the calling Claude Code session. A subagent shares the
/// shell environment of its parent, so its command must name its own child session.
pub fn agent_verb(command: &str, session: &str, subagent: bool) -> Option<&'static str> {
    let (verb, sessions) = agent_command(command)?;
    let named = sessions.iter().all(|value| value == session);
    (named && (!subagent || !sessions.is_empty())).then_some(verb)
}

/// An agent verb that `command` may run through the `adlc-next` program, in any shell form.
/// A word names the program when its last path part is `adlc-next`, with or without a
/// Windows program extension. Quotes and `+` joins do not hide a word.
fn names_agent_verb(command: &str) -> Option<&'static str> {
    if let Some((verb, _)) = agent_command(command) {
        return Some(verb);
    }
    let text: String = command
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+'))
        .collect::<String>()
        .to_ascii_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'))
        .collect();
    let program = words.iter().any(|word| {
        matches!(
            word.trim_end_matches('.'),
            "adlc-next"
                | "adlc-next.exe"
                | "adlc-next.cmd"
                | "adlc-next.bat"
                | "adlc-next.com"
                | "adlc-next.ps1"
        )
    });
    if !program {
        return None;
    }
    AGENT_VERBS
        .iter()
        .copied()
        .find(|verb| words.contains(verb))
}

/// What a hook prints and how it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutput {
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub code: i32,
}

impl HookOutput {
    fn silent() -> Self {
        HookOutput {
            stdout: None,
            stderr: None,
            code: 0,
        }
    }

    fn print(value: Value) -> Self {
        HookOutput {
            stdout: Some(value.to_string()),
            stderr: None,
            code: 0,
        }
    }

    /// A non-blocking error: Claude Code shows the text and goes on.
    fn notice(text: String) -> Self {
        HookOutput {
            stdout: None,
            stderr: Some(format!("adlc-next: {text}")),
            code: 1,
        }
    }

    fn deny(reason: &str, next: &str) -> Self {
        let text = match (reason.trim(), next.trim()) {
            (reason, "") => reason.to_string(),
            ("", next) => next.to_string(),
            (reason, next) => format!("{reason} Next: {next}"),
        };
        HookOutput::print(json!({"hookSpecificOutput":{
            "hookEventName":"PreToolUse",
            "permissionDecision":"deny",
            "permissionDecisionReason":format!("adlc-next: {text}"),
        }}))
    }
}

/// Where a hook writes what it learned for the command line.
pub trait EnvFile {
    fn append(&mut self, text: &str) -> std::io::Result<()>;
}

/// The file that Claude Code names in `CLAUDE_ENV_FILE`. Its lines apply to later shell commands.
pub struct ClaudeEnvFile<'a>(pub &'a Path);

impl EnvFile for ClaudeEnvFile<'_> {
    fn append(&mut self, text: &str) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.0)?;
        file.write_all(text.as_bytes())
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The id of the Claude Code session, or of a subagent inside it, and its parent.
fn sessions(input: &Value) -> Option<(String, Option<String>)> {
    let session = input["session_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())?;
    match input["agent_id"].as_str().filter(|s| !s.trim().is_empty()) {
        // A subagent runs inside the parent session; its calls belong to a child session.
        Some(agent) => Some((format!("{session}:{agent}"), Some(session.to_string()))),
        None => Some((session.to_string(), None)),
    }
}

/// Handles one hook. `handle` answers one core request, as `serve` would.
pub fn hook(
    event: &str,
    stdin: &str,
    handle: &mut dyn FnMut(&Value) -> Value,
    env_file: Option<&mut dyn EnvFile>,
) -> HookOutput {
    let Some(&(_, claude_event)) = EVENTS.iter().find(|(name, _)| *name == event) else {
        let names: Vec<_> = EVENTS.iter().map(|(name, _)| *name).collect();
        return HookOutput {
            stdout: None,
            stderr: Some(format!(
                "adlc-next: `{event}` is not a hook event. Use one of: {}.",
                names.join(", ")
            )),
            // Exit 2 would block the call or the stop in Claude Code, so a setup error exits 1.
            code: 1,
        };
    };
    let guard = event == "pre-tool-use";
    let input = match serde_json::from_str::<Value>(stdin) {
        Ok(input) if input.is_object() => input,
        _ => {
            let reason = "The hook input is not one JSON object.";
            let next =
                "Check that Claude Code runs `adlc-next hook` as a command hook, then retry.";
            return if guard {
                HookOutput::deny(reason, next)
            } else {
                HookOutput::notice(format!("{reason} {next}"))
            };
        }
    };
    if let Some(named) = input["hook_event_name"].as_str()
        && named != claude_event
    {
        let reason = format!("The hook for `{event}` got the Claude Code event `{named}`.");
        let next = format!("Run `adlc-next hook {event}` only for the {claude_event} event.");
        return if guard {
            HookOutput::deny(&reason, &next)
        } else {
            HookOutput::notice(format!("{reason} {next}"))
        };
    }
    let Some((session, parent)) = sessions(&input) else {
        let reason = "The hook input has no `session_id`.";
        let next = "Update Claude Code, then retry.";
        return if guard {
            HookOutput::deny(reason, next)
        } else {
            HookOutput::notice(format!("{reason} {next}"))
        };
    };
    match event {
        "pre-tool-use" => pre_tool_use(&input, session, parent, handle),
        "stop" => stop(&input, session, handle),
        _ => session_start(&input, &session, env_file),
    }
}

/// The guard's tool name and arguments for a `PreToolUse` hook input, or the reason and
/// next action of a denial. Claude Code runs a call from the folder in `cwd`, and a `cd`
/// in an earlier `Bash` call moves that folder. So `cwd` becomes the shell `workdir`, and
/// relative paths of the mapped tools start at it.
pub fn guard_call(input: &Value) -> Result<(String, Value), (String, String)> {
    let Some(tool) = input["tool_name"].as_str().filter(|t| !t.is_empty()) else {
        return Err((
            "The hook input has no `tool_name`.".into(),
            "Update Claude Code, then retry.".into(),
        ));
    };
    let cwd = match input.get("cwd") {
        None => None,
        Some(Value::String(cwd)) if Path::new(cwd).has_root() => Some(cwd.as_str()),
        Some(_) => {
            return Err((
                "The hook input has a `cwd` that is not an absolute folder path, so the guard cannot tell where the call runs.".into(),
                "Update Claude Code, then retry.".into(),
            ));
        }
    };
    let empty = json!({});
    let tool_input = input.get("tool_input").unwrap_or(&empty);
    // The shell form of an agent verb is the agent's tool call, as `adlc_next` is in OpenCode.
    let (session, parent) = sessions(input).unwrap_or_default();
    let subagent = parent.is_some();
    if tool == "Bash"
        && let Some(command) = tool_input["command"].as_str()
    {
        if let Some(verb) = agent_verb(command, &session, subagent) {
            return Ok(("adlc_next".to_string(), json!({"action": verb})));
        }
        if subagent && let Some(verb) = names_agent_verb(command) {
            // Without its own id, the verb would run as the parent, which holds the run.
            return Err((
                format!(
                    "A subagent runs adlc-next verbs as its own session `{session}`, not as the session that started it."
                ),
                format!(
                    "Run `adlc-next --session {} {verb}` instead.",
                    shell_quote(&session)
                ),
            ));
        }
    }
    let (name, mut args) = tool_call(tool, tool_input);
    let (Some(cwd), Some(object)) = (cwd, args.as_object_mut()) else {
        return Ok((name, args));
    };
    if name == "bash" {
        match object.get("workdir") {
            None | Some(Value::Null) => {
                object.insert("workdir".into(), json!(cwd));
            }
            Some(Value::String(workdir)) if workdir == cwd => {}
            Some(_) => {
                return Err((
                    "The `Bash` call names a `workdir` that differs from the hook `cwd`, so the guard cannot tell where it runs.".into(),
                    "Run the command without a `workdir` argument.".into(),
                ));
            }
        }
    } else if name != tool {
        // A mapped tool reads a relative path from the current folder. Unmapped tools keep
        // their arguments, so the guard reads them from the repository root.
        for key in ["filePath", "path"] {
            if let Some(Value::String(path)) = object.get(key)
                && !path.is_empty()
                && !Path::new(path).has_root()
            {
                let joined = join(cwd, path);
                object.insert(key.into(), json!(joined));
            }
        }
    }
    Ok((name, args))
}

/// `path` under the folder `cwd`, with the separator that `cwd` uses.
fn join(cwd: &str, path: &str) -> String {
    if cwd.ends_with(['/', '\\']) {
        format!("{cwd}{path}")
    } else if cwd.contains('/') {
        format!("{cwd}/{path}")
    } else {
        format!("{cwd}\\{path}")
    }
}

fn pre_tool_use(
    input: &Value,
    session: String,
    parent: Option<String>,
    handle: &mut dyn FnMut(&Value) -> Value,
) -> HookOutput {
    let (tool, args) = match guard_call(input) {
        Ok(call) => call,
        Err((reason, next)) => return HookOutput::deny(&reason, &next),
    };
    let reply = handle(&json!({
        "op": "tool-before",
        "session": session,
        "parentSession": parent,
        "tool": tool,
        "args": args,
    }));
    match (reply["ok"].as_bool(), reply["decision"].as_str()) {
        // Allow defers to Claude Code's own permission check; it never skips it.
        (Some(true), Some("allow")) => HookOutput::silent(),
        (Some(true), Some("deny")) => HookOutput::deny(
            reply["reason"].as_str().unwrap_or_default(),
            reply["next"].as_str().unwrap_or_default(),
        ),
        _ => HookOutput::deny(
            reply["message"]
                .as_str()
                .unwrap_or("The core gave no decision for this call."),
            reply["next"]
                .as_str()
                .unwrap_or("Run adlc-next doctor, then retry the call."),
        ),
    }
}

fn stop(input: &Value, session: String, handle: &mut dyn FnMut(&Value) -> Value) -> HookOutput {
    // A subagent's stop is not the end of the owner's turn.
    if input["agent_id"].as_str().is_some_and(|a| !a.is_empty()) {
        return HookOutput::silent();
    }
    let reply = handle(&json!({"op": "turn-ended", "session": session}));
    if reply["ok"] != true {
        return HookOutput::notice(format!(
            "{} {}",
            reply["message"]
                .as_str()
                .unwrap_or("turn-ended was refused."),
            reply["next"].as_str().unwrap_or_default()
        ));
    }
    match reply["nudge"].as_str().filter(|n| !n.trim().is_empty()) {
        // Blocking the stop hands the nudge to the agent as its next instruction.
        Some(nudge) => HookOutput::print(json!({"decision": "block", "reason": nudge})),
        None => HookOutput::silent(),
    }
}

fn session_start(input: &Value, session: &str, env_file: Option<&mut dyn EnvFile>) -> HookOutput {
    let model = input["model"]
        .as_str()
        .filter(|m| !m.is_empty() && !m.chars().any(char::is_whitespace));
    let mut lines = format!(
        "export {HARNESS_ENV}={HARNESS}\nexport {SESSION_ENV}={}\n",
        shell_quote(session)
    );
    match model {
        Some(model) => lines.push_str(&format!("export {MODEL_ENV}={}\n", shell_quote(model))),
        None => lines.push_str(&format!("unset {MODEL_ENV}\n")),
    }
    let saved = env_file.is_some_and(|file| file.append(&lines).is_ok());
    let how = if saved {
        "Run its verbs in the shell as `adlc-next <verb>`, for example `adlc-next next`."
            .to_string()
    } else {
        format!(
            "Run its verbs in the shell with this session id, as `adlc-next --session {} <verb>`.",
            shell_quote(session)
        )
    };
    let context = format!(
        "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session. {how} Where a packet or reply says to call adlc_next with action X, run the verb X instead. Relay owner questions and refusals word for word."
    );
    HookOutput::print(json!({"hookSpecificOutput":{
        "hookEventName":"SessionStart",
        "additionalContext":context,
    }}))
}

/// The Claude Code settings files that can hold hooks: the user's, then the project's.
pub fn settings_files(
    get: impl Fn(&str) -> Option<String>,
    project: Option<&Path>,
) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let user = get("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            get("HOME")
                .or_else(|| get("USERPROFILE"))
                .filter(|home| !home.is_empty())
                .map(|home| Path::new(&home).join(".claude"))
        });
    if let Some(user) = user {
        files.push(user.join("settings.json"));
    }
    if let Some(project) = project {
        files.push(project.join(".claude/settings.json"));
        files.push(project.join(".claude/settings.local.json"));
    }
    files
}

/// True when a hook command runs `event` through `adlc-next hook` or the adapter's `hook.mjs`.
fn runs_event(command: &str, event: &str) -> bool {
    let words: Vec<&str> = command
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'']))
        .collect();
    command.contains("adlc-next")
        && words
            .windows(2)
            .any(|pair| pair[1] == event && (pair[0] == "hook" || pair[0].ends_with("hook.mjs")))
}

/// The `doctor` line for the Claude Code hooks, or `None` when no settings file mentions
/// adlc-next. `files` pairs each settings file with its text, when it could be read.
pub fn doctor_line(files: &[(std::path::PathBuf, Option<String>)]) -> Option<String> {
    let mentioned: Vec<_> = files
        .iter()
        .filter(|(_, text)| text.as_deref().is_some_and(|t| t.contains("adlc-next")))
        .collect();
    if mentioned.is_empty() {
        return None;
    }
    let where_ = mentioned
        .iter()
        .map(|(path, _)| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let mut missing = Vec::new();
    for (event, claude_event) in EVENTS {
        let found = mentioned.iter().any(|(_, text)| {
            let Some(settings) = text
                .as_deref()
                .and_then(|t| serde_json::from_str::<Value>(t).ok())
            else {
                return false;
            };
            settings["hooks"][claude_event]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
                .filter_map(|hook| hook["command"].as_str())
                .any(|command| runs_event(command, event))
        });
        if !found {
            missing.push(*claude_event);
        }
    }
    Some(if missing.is_empty() {
        format!("claude-code-hooks: ok ({where_})")
    } else {
        format!(
            "claude-code-hooks: missing: {} in {where_}. Fix: add the hooks of adapters/claude-code/settings.json, then restart Claude Code",
            missing.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Saved(String);
    impl EnvFile for Saved {
        fn append(&mut self, text: &str) -> std::io::Result<()> {
            self.0.push_str(text);
            Ok(())
        }
    }

    fn run(event: &str, input: Value, reply: Value) -> (HookOutput, Vec<Value>) {
        let mut sent = Vec::new();
        let output = hook(
            event,
            &input.to_string(),
            &mut |request| {
                sent.push(request.clone());
                reply.clone()
            },
            None,
        );
        (output, sent)
    }

    fn stdout(output: &HookOutput) -> Value {
        serde_json::from_str(output.stdout.as_deref().unwrap()).unwrap()
    }

    #[test]
    fn a_write_maps_to_the_guard_and_a_denial_prints_a_deny_decision() {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","hook_event_name":"PreToolUse","tool_name":"Write",
                "tool_input":{"file_path":"src/lib.rs","content":"x"}}),
            json!({"ok":true,"decision":"deny","reason":"Not in this step.","next":"Call next."}),
        );
        assert_eq!(
            sent,
            [
                json!({"op":"tool-before","session":"s-1","parentSession":null,"tool":"write","args":{"filePath":"src/lib.rs","content":"x"}})
            ]
        );
        let out = stdout(&output);
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(
            out["hookSpecificOutput"]["permissionDecisionReason"],
            "adlc-next: Not in this step. Next: Call next."
        );
        assert_eq!(output.code, 0);
    }

    #[test]
    fn an_allowed_call_prints_nothing_so_claude_code_still_asks_for_permission() {
        let (output, _) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Read","tool_input":{"file_path":"a"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(output, HookOutput::silent());
    }

    #[test]
    fn a_refused_or_broken_guard_reply_denies_the_call() {
        let (output, _) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"ls"}}),
            json!({"ok":false,"code":"state-io","message":"Cannot read the run.","next":"Run adlc-next doctor."}),
        );
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
        let (output, sent) = run("pre-tool-use", json!({"tool_name":"Bash"}), json!({}));
        assert!(sent.is_empty());
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
        let mut called = false;
        let output = hook(
            "pre-tool-use",
            "not json",
            &mut |_| {
                called = true;
                json!({})
            },
            None,
        );
        assert!(!called);
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }

    #[test]
    fn a_subagent_call_is_a_child_of_the_session() {
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Edit",
                "tool_input":{"file_path":"x","old_string":"a","new_string":"b"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["session"], "s-1:a-1");
        assert_eq!(sent[0]["parentSession"], "s-1");
        assert_eq!(sent[0]["tool"], "edit");
    }

    #[test]
    fn tool_names_and_path_keys_map_to_the_guard_shapes() {
        let cases = [
            (
                "Bash",
                json!({"command":"ls"}),
                "bash",
                json!({"command":"ls"}),
            ),
            ("LS", json!({"path":"src"}), "list", json!({"path":"src"})),
            (
                "NotebookEdit",
                json!({"notebook_path":"n.ipynb","new_source":"x"}),
                "edit",
                json!({"filePath":"n.ipynb","new_source":"x"}),
            ),
            (
                "MultiEdit",
                json!({"file_path":"a","edits":[]}),
                "multiedit",
                json!({"filePath":"a","edits":[]}),
            ),
            ("Task", json!({"prompt":"p"}), "task", json!({"prompt":"p"})),
            (
                "mcp__x__write_file",
                json!({"path":"a"}),
                "mcp__x__write_file",
                json!({"path":"a"}),
            ),
        ];
        for (tool, input, name, args) in cases {
            assert_eq!(tool_call(tool, &input), (name.to_string(), args), "{tool}");
        }
    }

    fn pre_tool_use_with(tool: &str, input: Value, cwd: Option<Value>) -> (HookOutput, Vec<Value>) {
        let mut hook = json!({"session_id":"s-1","tool_name":tool,"tool_input":input});
        if let Some(cwd) = cwd {
            hook["cwd"] = cwd;
        }
        run("pre-tool-use", hook, json!({"ok":true,"decision":"allow"}))
    }

    #[test]
    fn the_hook_cwd_is_the_bash_workdir_and_the_start_of_relative_paths() {
        let (_, sent) = pre_tool_use_with(
            "Bash",
            json!({"command":"rm fee_test.rs"}),
            Some(json!("/work/repo/tests")),
        );
        assert_eq!(
            sent[0]["args"],
            json!({"command":"rm fee_test.rs","workdir":"/work/repo/tests"})
        );
        for (tool, input, key) in [
            (
                "Write",
                json!({"file_path":"fee_test.rs","content":"x"}),
                "filePath",
            ),
            (
                "Edit",
                json!({"file_path":"fee_test.rs","old_string":"a","new_string":"b"}),
                "filePath",
            ),
            ("Read", json!({"file_path":"fee_test.rs"}), "filePath"),
            (
                "NotebookEdit",
                json!({"notebook_path":"fee_test.rs","new_source":"x"}),
                "filePath",
            ),
            (
                "Grep",
                json!({"pattern":"fee","path":"fee_test.rs"}),
                "path",
            ),
        ] {
            let (_, sent) = pre_tool_use_with(tool, input, Some(json!("/work/repo/tests/")));
            assert_eq!(
                sent[0]["args"][key], "/work/repo/tests/fee_test.rs",
                "{tool}"
            );
        }
        let (_, sent) = pre_tool_use_with(
            "Write",
            json!({"file_path":"/work/repo/src/lib.rs","content":"x"}),
            Some(json!("/work/repo/tests")),
        );
        assert_eq!(sent[0]["args"]["filePath"], "/work/repo/src/lib.rs");
        // A tool without a mapping keeps its arguments.
        let (_, sent) = pre_tool_use_with(
            "mcp__x__write_file",
            json!({"path":"a"}),
            Some(json!("/work/repo/tests")),
        );
        assert_eq!(sent[0]["args"], json!({"path":"a"}));
        // An agent verb stays the agent tool.
        let (_, sent) = pre_tool_use_with(
            "Bash",
            json!({"command":"adlc-next next"}),
            Some(json!("/work/repo/tests")),
        );
        assert_eq!(sent[0]["tool"], "adlc_next");
    }

    #[test]
    fn a_hook_without_cwd_keeps_paths_from_the_repository_root() {
        let (_, sent) = pre_tool_use_with("Bash", json!({"command":"rm fee_test.rs"}), None);
        assert_eq!(sent[0]["args"], json!({"command":"rm fee_test.rs"}));
        let (_, sent) = pre_tool_use_with("Write", json!({"file_path":"a.rs","content":"x"}), None);
        assert_eq!(sent[0]["args"]["filePath"], "a.rs");
    }

    #[test]
    fn a_cwd_that_is_not_an_absolute_folder_or_a_second_workdir_denies_the_call() {
        for cwd in [json!(7), json!(null), json!({}), json!(""), json!("tests")] {
            for tool in ["Bash", "Read"] {
                let (output, sent) = pre_tool_use_with(
                    tool,
                    json!({"command":"ls","file_path":"README.md"}),
                    Some(cwd.clone()),
                );
                assert!(sent.is_empty(), "{tool} {cwd}");
                let out = stdout(&output);
                assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
                assert!(
                    out["hookSpecificOutput"]["permissionDecisionReason"]
                        .as_str()
                        .unwrap()
                        .contains("`cwd`"),
                    "{out}"
                );
            }
        }
        let (output, sent) = pre_tool_use_with(
            "Bash",
            json!({"command":"ls","workdir":"/work/repo"}),
            Some(json!("/work/repo/tests")),
        );
        assert!(sent.is_empty());
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
        let (_, sent) = pre_tool_use_with(
            "Bash",
            json!({"command":"ls","workdir":"/work/repo/tests"}),
            Some(json!("/work/repo/tests")),
        );
        assert_eq!(sent[0]["args"]["workdir"], "/work/repo/tests");
    }

    #[test]
    fn the_cwd_vectors_hold_without_the_binary() {
        let vectors = include_str!("../../../conformance/vectors/adapter/claude-code-cwd.jsonl");
        let mut input = String::new();
        let mut expected = Vec::new();
        for line in vectors.lines().filter(|line| !line.trim().is_empty()) {
            let mut case: Value = serde_json::from_str(line).unwrap();
            expected.push((case["id"].clone(), case["expect"]["decision"].clone()));
            case.as_object_mut().unwrap().remove("expect");
            input.push_str(&format!("{case}\n"));
        }
        let mut output = Vec::new();
        crate::conformance::run("tool-before", input.as_bytes(), &mut output).unwrap();
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), expected.len());
        for ((id, decision), reply) in expected.iter().zip(&replies) {
            assert_eq!(&reply["id"], id);
            assert_eq!(&reply["decision"], decision, "{reply}");
        }
    }

    #[test]
    fn a_nudge_blocks_the_stop_and_silence_lets_it_end() {
        let (output, sent) = run(
            "stop",
            json!({"session_id":"s-1","hook_event_name":"Stop","stop_hook_active":false}),
            json!({"ok":true,"nudge":"Call done."}),
        );
        assert_eq!(sent, [json!({"op":"turn-ended","session":"s-1"})]);
        assert_eq!(
            stdout(&output),
            json!({"decision":"block","reason":"Call done."})
        );
        let (output, _) = run(
            "stop",
            json!({"session_id":"s-1"}),
            json!({"ok":true,"nudge":null}),
        );
        assert_eq!(output, HookOutput::silent());
        let (output, sent) = run(
            "stop",
            json!({"session_id":"s-1","agent_id":"a-1"}),
            json!({"ok":true,"nudge":"Call done."}),
        );
        assert!(sent.is_empty());
        assert_eq!(output, HookOutput::silent());
    }

    #[test]
    fn session_start_saves_the_session_and_model_for_the_command_line() {
        let mut saved = Saved(String::new());
        let output = hook(
            "session-start",
            &json!({"session_id":"it's","hook_event_name":"SessionStart","source":"startup","model":"synthetic-model"}).to_string(),
            &mut |_| panic!("session-start sends no request"),
            Some(&mut saved),
        );
        assert_eq!(
            saved.0,
            "export ADLC_NEXT_HARNESS=claude-code\nexport ADLC_NEXT_SESSION='it'\\''s'\nexport ADLC_NEXT_HARNESS_MODEL='synthetic-model'\n"
        );
        let context = stdout(&output)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(context.contains("`adlc-next next`"), "{context}");
        let output = hook(
            "session-start",
            &json!({"session_id":"s-2"}).to_string(),
            &mut |_| json!({}),
            None,
        );
        let context = stdout(&output)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(context.contains("--session 's-2'"), "{context}");
    }

    #[test]
    fn an_unknown_event_or_a_mismatched_event_name_is_an_error() {
        let output = hook("post-tool-use", "{}", &mut |_| json!({}), None);
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_none());
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s","hook_event_name":"PostToolUse","tool_name":"Write"}),
            json!({}),
        );
        assert!(sent.is_empty());
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }

    #[test]
    fn the_verb_table_lists_every_hook_event() {
        let verb = crate::verbs::find("hook").unwrap();
        let names: Vec<_> = EVENTS.iter().map(|(name, _)| *name).collect();
        assert!(
            matches!(verb.args, [crate::verbs::Values::Fixed(listed)] if *listed == names.as_slice())
        );
    }

    #[test]
    fn the_command_line_reads_the_harness_from_the_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(cli_harness(env(&[])), Ok(None));
        assert_eq!(
            cli_harness(env(&[
                (HARNESS_ENV, "claude-code"),
                (SESSION_ENV, "s-1"),
                (MODEL_ENV, " ")
            ])),
            Ok(Some(CliHarness {
                session: Some("s-1".into()),
                model: None
            }))
        );
        assert!(cli_harness(env(&[(HARNESS_ENV, "other")])).is_err());
        let caps = capabilities();
        assert_eq!(caps["modelPerDispatch"], false);
        assert_eq!(
            caps.as_object().unwrap().len(),
            crate::engine::adapter::CAPABILITIES.len()
        );
        assert_eq!(harness_report(Some("m"))["sessionModel"], "m");
        assert!(harness_report(None).get("sessionModel").is_none());
    }

    #[test]
    fn doctor_names_missing_claude_code_hooks_only_when_adlc_next_is_configured() {
        let path = std::path::PathBuf::from("/synthetic/.claude/settings.json");
        assert_eq!(doctor_line(&[(path.clone(), None)]), None);
        assert_eq!(
            doctor_line(&[(path.clone(), Some("{\"hooks\":{}}".into()))]),
            None
        );
        let full = include_str!("../../../adapters/claude-code/settings.json");
        assert_eq!(
            doctor_line(&[(path.clone(), Some(full.into()))]),
            Some("claude-code-hooks: ok (/synthetic/.claude/settings.json)".into())
        );
        let partial = json!({"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]}]}});
        let line = doctor_line(&[(path, Some(partial.to_string()))]).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: missing: SessionStart, Stop in "),
            "{line}"
        );
    }

    #[test]
    fn only_a_plain_agent_verb_command_is_the_agent_tool() {
        for (command, verb) in [
            ("adlc-next next", Some("next")),
            ("adlc-next done", Some("done")),
            ("adlc-next --session s-1 done", Some("done")),
            ("adlc-next --run T-1 status --json", Some("status")),
            (
                "adlc-next start 'Fix it; then $HOME & `x` > y'",
                Some("start"),
            ),
            (
                "adlc-next answer D1 'Keep the old behavior'",
                Some("answer"),
            ),
            ("adlc-next --session other done", None),
            ("adlc-next stop", None),
            ("adlc-next approve", None),
            ("adlc-next dashboard --once", None),
            ("adlc-next next > notes.txt", None),
            ("adlc-next next; rm -rf src", None),
            ("adlc-next next && touch x", None),
            ("adlc-next answer D1 \"$TEXT\"", None),
            ("adlc-next answer D1 $(cat x)", None),
            ("adlc-next start 'open", None),
            ("ADLC_NEXT_EVAL=x adlc-next next", None),
            ("env adlc-next next", None),
            ("./adlc-next next", None),
            ("/usr/local/bin/adlc-next next", None),
            ("adlc-next next <<< x", None),
            ("adlc-next --verbose next", None),
            ("adlc-next next | tee x", None),
            ("adlc-next next\ntouch x", None),
            ("adlc-next next # note", None),
            ("adlc-next answer D1 it\\'s", None),
            ("adlc-next", None),
        ] {
            assert_eq!(agent_verb(command, "s-1", false), verb, "{command}");
        }
    }

    #[test]
    fn a_subagent_agent_verb_must_name_its_own_child_session() {
        for (command, verb) in [
            ("adlc-next --session s-1:a-1 done", Some("done")),
            (
                "adlc-next --run T-1 --session s-1:a-1 status",
                Some("status"),
            ),
            ("adlc-next done", None),
            ("adlc-next --run T-1 next", None),
            ("adlc-next --session s-1 done", None),
            ("adlc-next --session s-1:a-1 --session s-1 done", None),
            ("adlc-next --session s-1:a-2 done", None),
        ] {
            assert_eq!(agent_verb(command, "s-1:a-1", true), verb, "{command}");
        }
    }

    #[test]
    fn a_subagent_verb_as_the_parent_is_denied_and_as_the_child_reaches_the_guard() {
        for command in ["adlc-next done", "adlc-next --session s-1 done"] {
            let (output, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert!(sent.is_empty(), "{command}");
            let out = stdout(&output);
            assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
            assert!(
                out["hookSpecificOutput"]["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .contains("Run `adlc-next --session 's-1:a-1' done` instead."),
                "{out}"
            );
        }
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":"adlc-next --session s-1:a-1 done"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "adlc_next");
        assert_eq!(sent[0]["session"], "s-1:a-1");
        assert_eq!(sent[0]["parentSession"], "s-1");
        // Any other shell form that runs an agent verb would run it as the parent.
        for command in [
            "adlc-next done 2>&1",
            "adlc-next done | cat",
            "adlc-next --session s-1:a-1 done; true",
            "ADLC_NEXT_SESSION=s-1 adlc-next done",
            "/usr/local/bin/adlc-next status",
            "\"adlc-next\" next",
            "cargo run -q --bin adlc-next -- done",
            "sh -c 'adlc-next answer D1 yes'",
        ] {
            let (output, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert!(sent.is_empty(), "{command}");
            assert_eq!(
                stdout(&output)["hookSpecificOutput"]["permissionDecision"],
                "deny",
                "{command}"
            );
        }
        // Commands that name no agent verb, or no adlc-next program, keep the shell guard.
        for command in [
            "cargo build --bin adlc-next",
            "git status",
            "adlc-next --version",
        ] {
            let (_, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert_eq!(sent[0]["tool"], "bash", "{command}");
        }
        // The main session keeps today's shell forms.
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done > x"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "bash");
    }

    #[test]
    fn an_agent_verb_in_the_shell_reaches_the_guard_as_the_agent_tool() {
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "adlc_next");
        assert_eq!(sent[0]["args"], json!({"action":"done"}));
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done > x"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "bash");
    }
}
