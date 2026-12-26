//! The hooks: `adlc-next hook <event>` reads one JSON object on stdin and prints Claude
//! Code's hook output.

use super::*;
use crate::native_question::HookText;
use adlc_paths::quote::shell_quote;
use adlc_paths::shell::single_quoted_words;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

/// What a hook prints and how it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutput {
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub code: i32,
}

impl HookOutput {
    pub(super) fn silent() -> Self {
        HookOutput {
            stdout: None,
            stderr: None,
            code: 0,
        }
    }

    pub(super) fn print(value: Value) -> Self {
        HookOutput {
            stdout: Some(value.to_string()),
            stderr: None,
            code: 0,
        }
    }

    /// A non-blocking error: Claude Code shows the text and goes on.
    pub(super) fn notice(text: String) -> Self {
        HookOutput {
            stdout: None,
            stderr: Some(format!("adlc-next: {text}")),
            code: 1,
        }
    }

    pub(super) fn deny(reason: &str, next: &str) -> Self {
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

/// The session's scratchpad folder, from the hook input's `scratchpad_dir`. Claude Code
/// writes that field itself, so the agent cannot choose the folder. The core checks it.
pub fn scratchpad(input: &Value) -> Option<&str> {
    input["scratchpad_dir"]
        .as_str()
        .filter(|folder| !folder.is_empty())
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
/// The largest hook input the core judges, in bytes. Judging costs time per byte.
pub const MAX_HOOK_INPUT: usize = 1024 * 1024;

pub fn hook(
    event: &str,
    stdin: &str,
    handle: &mut dyn FnMut(&Value) -> Value,
    env_file: Option<&mut dyn EnvFile>,
) -> HookOutput {
    hook_with_learnings(
        event,
        stdin,
        handle,
        &mut |_, _| None,
        env_file,
        &mut || None,
    )
}

/// Handles one hook as [`hook`] does. A completed `AskUserQuestion` call goes to
/// `prompt_answers` with the session and the harness-neutral completed prompt
/// (`tool`, `questions`, `shown`, `answers`); it returns the text for the agent and the
/// text for the person.
/// A valid `session-start` also calls `learnings` once and
/// adds the summary it gives to the context. `None` adds nothing. The summary never changes
/// the exit code, so it can never block the session start.
pub fn hook_with_learnings(
    event: &str,
    stdin: &str,
    handle: &mut dyn FnMut(&Value) -> Value,
    prompt_answers: &mut dyn FnMut(&str, &Value) -> Option<HookText>,
    env_file: Option<&mut dyn EnvFile>,
    learnings: &mut dyn FnMut() -> Option<String>,
) -> HookOutput {
    hook_at_start(
        event,
        stdin,
        handle,
        prompt_answers,
        env_file,
        learnings,
        &mut || McpAtStart::Loaded,
        None,
    )
}

/// Handles one hook as [`hook_with_learnings`] does. A valid `session-start` also calls
/// `mcp` once. The context names the `adlc_next` tool only when `mcp` says that Claude Code
/// loaded its server. Otherwise it says why the tool is missing and gives the shell verbs.
/// `project` is the real top-level folder of the project's repository, when the hook found it.
#[allow(clippy::too_many_arguments)]
pub fn hook_at_start(
    event: &str,
    stdin: &str,
    handle: &mut dyn FnMut(&Value) -> Value,
    prompt_answers: &mut dyn FnMut(&str, &Value) -> Option<HookText>,
    env_file: Option<&mut dyn EnvFile>,
    learnings: &mut dyn FnMut() -> Option<String>,
    mcp: &mut dyn FnMut() -> McpAtStart,
    project: Option<&Path>,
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
    if stdin.len() > MAX_HOOK_INPUT {
        let reason = "The hook input is over the 1 MiB cap.";
        let next = "Use a smaller tool input, such as a shorter command or a file write in parts.";
        return if guard {
            HookOutput::deny(reason, next)
        } else {
            HookOutput::notice(format!("{reason} {next}"))
        };
    }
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
        "pre-tool-use" => pre_tool_use(&input, session, parent, handle, prompt_answers),
        "stop" => stop(&input, session, handle),
        "post-tool-use" => post_tool_use(&input, &session, prompt_answers),
        _ => session_start(&input, &session, env_file, learnings(), &mcp(), project),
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
    // Every call to the core's MCP server is judged here. A call that does not map to an
    // agent verb is denied, so it never reaches the reading of unmapped tools.
    if tool == mcp_tool_name() {
        let verb = mcp_call(tool_input, &session)?;
        // The server starts in one folder for the whole session. The core records the
        // session's folder from this call, and the server acts there.
        let mut args = json!({"action": verb});
        if let Some(cwd) = cwd {
            args["workdir"] = json!(cwd);
        }
        return Ok(("adlc_next".to_string(), args));
    }
    if tool.starts_with(&format!("mcp__{MCP_SERVER}__")) {
        return Err((
            format!("The {MCP_SERVER} MCP server has no tool `{tool}`."),
            format!("Call the {MCP_TOOL} tool."),
        ));
    }
    if (tool == "Bash" || monitor_command(tool, tool_input))
        && let Some(command) = tool_input["command"].as_str()
    {
        if let Some(verb) = agent_verb(command, &session, subagent) {
            // The verb runs in the shell's folder. The core checks that this folder is in
            // the project's repository, where the guard looks for runs.
            let mut args = json!({"action": verb});
            if let Some(cwd) = cwd {
                args["workdir"] = json!(cwd);
            }
            return Ok(("adlc_next".to_string(), args));
        }
        if subagent && let Some(verb) = names_agent_verb(command) {
            // The guard reads only plain words and single-quoted text. A command it cannot
            // read may name the right session, so the session flag is not the cause.
            if single_quoted_words(command).is_none() {
                return Err((
                    "The guard could not read this adlc-next command, so it cannot tell which session runs it. It reads only one command of plain words and single-quoted text, without double quotes, `$`, backslashes, parentheses, redirects, pipes or chains.".into(),
                    format!(
                        "Run `adlc-next --session {} {verb} …` alone, with each argument as a plain word or in single quotes, for example --test-report 'tests/a.rs: the expected total (12) is wrong'.",
                        shell_quote(&session)
                    ),
                ));
            }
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
    prompt_answers: &mut dyn FnMut(&str, &Value) -> Option<HookText>,
) -> HookOutput {
    let (tool, args) = match guard_call(input) {
        Ok(call) => call,
        Err((reason, next)) => return HookOutput::deny(&reason, &next),
    };
    let mut request = json!({
        "op": "tool-before",
        "session": session,
        "parentSession": parent,
        "harness": HARNESS,
        "tool": tool,
        "args": args,
        // Whether a person answers this session's native prompt: the core offers the
        // prompt in a packet only then.
        "attended": attended(input),
        "mode": input["permission_mode"],
    });
    if let Some(folder) = scratchpad(input) {
        request["scratchpad"] = json!(folder);
    }
    let reply = handle(&request);
    match (reply["ok"].as_bool(), reply["decision"].as_str()) {
        // Allow defers to Claude Code's own permission check; it never skips it.
        (Some(true), Some("allow")) => {
            // The core records a question call that the guard let through, so the
            // PostToolUse hook can tell that Claude Code showed that exact prompt.
            if input["tool_name"].as_str() == Some(POST_TOOL_MATCHER)
                && let Some(text) = prompt_answers(
                    &session,
                    &json!({
                        "phase": "allowed",
                        "tool": POST_TOOL_MATCHER,
                        "id": input["tool_use_id"],
                        "questions": input["tool_input"]["questions"],
                    }),
                )
                .and_then(|text| text.person)
            {
                // Claude Code shows a hook's system message to the person. The core writes
                // it, so the person reads the core's plan beside the approval prompt. It
                // carries no permission decision, so Claude Code's own check still applies.
                return HookOutput::print(json!({"systemMessage": text}));
            }
            // A brief that the core gave out names its subagent. The new input carries no
            // permission decision, so Claude Code's own check still applies to the call.
            if let Some(title) = reply["description"].as_str()
                && matches!(input["tool_name"].as_str(), Some("Task" | "Agent"))
                && let Some(tool_input) = input["tool_input"].as_object()
                && tool_input.get("description").and_then(Value::as_str) != Some(title)
            {
                let mut updated = tool_input.clone();
                updated.insert("description".into(), json!(title));
                return HookOutput::print(json!({"hookSpecificOutput":{
                    "hookEventName":"PreToolUse",
                    "updatedInput":updated,
                }}));
            }
            HookOutput::silent()
        }
        (Some(true), Some("deny")) => HookOutput::deny(
            reply["reason"].as_str().unwrap_or_default(),
            reply["next"].as_str().unwrap_or_default(),
        ),
        _ => HookOutput::deny(
            refusal_text(&reply, "message").unwrap_or("The core gave no decision for this call."),
            refusal_text(&reply, "next").unwrap_or("Run adlc-next doctor, then retry the call."),
        ),
    }
}

/// A refusal nests its text under `refusal`, as `Refusal::to_json` writes it. A flat field is the fallback.
fn refusal_text<'a>(reply: &'a Value, field: &str) -> Option<&'a str> {
    reply["refusal"][field]
        .as_str()
        .or_else(|| reply[field].as_str())
}

/// A completed `AskUserQuestion` call. The core binds the person's answers from the tool
/// response to its open questions, or says why it recorded nothing. Other tools pass.
fn post_tool_use(
    input: &Value,
    session: &str,
    prompt_answers: &mut dyn FnMut(&str, &Value) -> Option<HookText>,
) -> HookOutput {
    if input["tool_name"].as_str() != Some(POST_TOOL_MATCHER) {
        return HookOutput::silent();
    }
    // Only the core's harness-neutral fields go on. The answers come from the tool
    // response, which Claude Code's permission prompt fills, never from the input.
    let completed = json!({
        "tool": POST_TOOL_MATCHER,
        "id": input["tool_use_id"],
        "questions": input["tool_input"]["questions"],
        "shown": input["tool_response"]["questions"],
        "answers": input["tool_response"]["answers"],
        // Whether a person can have answered: the core records nothing otherwise.
        "attended": attended(input),
        "mode": input["permission_mode"],
    });
    let Some(text) = prompt_answers(session, &completed) else {
        return HookOutput::silent();
    };
    let mut output = serde_json::Map::new();
    // Claude Code shows a hook's system message to the person, so a prompt whose answer
    // acted on nothing is never silent for the person who answered it.
    if let Some(person) = text.person {
        output.insert("systemMessage".into(), json!(person));
    }
    if let Some(agent) = text.agent {
        output.insert(
            "hookSpecificOutput".into(),
            json!({"hookEventName":"PostToolUse","additionalContext":agent}),
        );
    }
    if output.is_empty() {
        return HookOutput::silent();
    }
    HookOutput::print(Value::Object(output))
}

fn stop(input: &Value, session: String, handle: &mut dyn FnMut(&Value) -> Value) -> HookOutput {
    // A subagent's stop is not the end of the owner's turn.
    if input["agent_id"].as_str().is_some_and(|a| !a.is_empty()) {
        return HookOutput::silent();
    }
    // The harness lets the core answer while a `done` call holds the run (contract §8).
    // Without a person to answer the prompt, the core does not ask through it again.
    let mut request = json!({
        "op": "turn-ended",
        "session": session,
        "harness": HARNESS,
        "attended": attended(input),
    });
    if input["stop_hook_active"].as_bool() == Some(true) {
        // The agent is already carrying an earlier block of this hook. The core caps repeats.
        request["stopHookActive"] = json!(true);
    }
    let reply = handle(&request);
    if reply["ok"] != true {
        return HookOutput::notice(format!(
            "{} {}",
            refusal_text(&reply, "message").unwrap_or("turn-ended was refused."),
            refusal_text(&reply, "next").unwrap_or_default()
        ));
    }
    match reply["nudge"].as_str().filter(|n| !n.trim().is_empty()) {
        // Blocking the stop hands the nudge to the agent as its next instruction.
        Some(nudge) => HookOutput::print(json!({"decision": "block", "reason": nudge})),
        None => HookOutput::silent(),
    }
}

fn session_start(
    input: &Value,
    session: &str,
    env_file: Option<&mut dyn EnvFile>,
    learnings: Option<String>,
    mcp: &McpAtStart,
    project: Option<&Path>,
) -> HookOutput {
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
    // Without a project, the variable stays unset and the project verbs refuse (fail closed).
    if let Some(project) = project.and_then(Path::to_str) {
        lines.push_str(&format!("export {PROJECT_ENV}={}\n", shell_quote(project)));
    }
    let saved = env_file.is_some_and(|file| file.append(&lines).is_ok());
    let verbs = if saved {
        "`adlc-next <verb>`, for example `adlc-next next`".to_string()
    } else {
        format!(
            "`adlc-next --session {} <verb>`, with this session id",
            shell_quote(session)
        )
    };
    let guards = "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session.";
    let relay = "Show the owner only the owner part of a question or refusal; keep agent verbs, parameters and recovery routes to yourself.";
    let context = match mcp {
        McpAtStart::Loaded => format!(
            "{guards} Call the {MCP_TOOL} tool with `session` set to `{}` and the action, for example action `next`. A subagent sets `session` to its own id, which a denial names. Without the tool, run the verbs in the shell as {verbs}. Where a packet or reply says to call {MCP_TOOL} with action X, use action X, or run the verb X. {relay}",
            session.replace('`', "'")
        ),
        McpAtStart::Unsure(why) => format!(
            "{guards} This Claude Code cloud session may hold the {MCP_TOOL} tool as a deferred tool, or may not have it, because {why}. To load it, call ToolSearch with query `{query}`. Then call the {MCP_TOOL} tool with `session` set to `{}` and the action, for example action `next`. A subagent sets `session` to its own id, which a denial names. When ToolSearch finds no such tool, run the agent verbs in the shell as {verbs}. Where a packet or reply says to call {MCP_TOOL} with action X, use action X, or run the verb X. {relay}",
            session.replace('`', "'"),
            query = mcp_tool_query(),
        ),
        McpAtStart::Missing(why) => format!(
            "{guards} This session has no {MCP_TOOL} tool, because {why}. Do not search for the tool. Run the agent verbs in the shell as {verbs}. Where a packet or reply says to call {MCP_TOOL} with action X, run the verb X in the shell. {relay}"
        ),
    };
    let context = match learnings {
        Some(learnings) => format!("{context}\n\n{learnings}"),
        None => context,
    };
    HookOutput::print(json!({"hookSpecificOutput":{
        "hookEventName":"SessionStart",
        "additionalContext":context,
    }}))
}

/// The environment variable that names the leader chat of a Claude Code session. A leader
/// chat sets it when it starts a child Claude Code session for a child run (contract §8,
/// "Session lookups"). Claude Code's hook input has no such field.
pub const LEADER_ENV: &str = "ADLC_NEXT_LEADER_SESSION";

/// Adds `leaderSession` to a top-level session's `tool-before` request, from the value of
/// [`LEADER_ENV`]. A subagent belongs to its parent session, which reports the leader, and an
/// empty value reports nothing. The core checks the id.
pub fn leader_link(request: &mut Value, leader: Option<&str>) {
    let Some(leader) = leader.map(str::trim).filter(|leader| !leader.is_empty()) else {
        return;
    };
    if request["op"] == "tool-before" && request["parentSession"].is_null() {
        request["leaderSession"] = json!(leader);
    }
}
