//! `adlc-next hook <event>`: Claude Code runs each hook as a shell command with one JSON
//! object on stdin (contract 7.3 and 8). The core maps the event to its own requests and
//! prints Claude Code's hook output. The adapter files only install the hooks.

use crate::native_question::HookText;
use adlc_paths::quote::shell_quote;
use adlc_paths::shell::{AgentCommand, agent_command, single_quoted_words};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

/// The events of `adlc-next hook`, with the Claude Code event that each one handles.
pub const EVENTS: &[(&str, &str)] = &[
    ("session-start", "SessionStart"),
    ("pre-tool-use", "PreToolUse"),
    ("post-tool-use", "PostToolUse"),
    ("stop", "Stop"),
];

/// The only tool whose completed calls the `post-tool-use` hook reads. Its group
/// in the settings matches only this tool.
pub const POST_TOOL_MATCHER: &str = crate::native_question::TOOL;

/// The value of `ADLC_NEXT_HARNESS` that the `session-start` hook sets.
pub const HARNESS: &str = "claude-code";
/// Names the harness for the command line. The `session-start` hook writes it.
pub const HARNESS_ENV: &str = "ADLC_NEXT_HARNESS";
/// The Claude Code session id. The command line uses it when `--session` is absent.
pub const SESSION_ENV: &str = "ADLC_NEXT_SESSION";
/// The model of the Claude Code session, when Claude Code reports it.
pub const MODEL_ENV: &str = "ADLC_NEXT_HARNESS_MODEL";
/// The real top-level folder of the Git repository that the Claude Code session was started
/// for. The `session-start` hook writes it.
pub const PROJECT_ENV: &str = "ADLC_NEXT_PROJECT";
/// The agent verbs that change run state or drive the gate. Under Claude Code, the command
/// line runs them only in the repository that the session was started for.
pub const PROJECT_VERBS: &[&str] = &["start", "next", "done", "answer", "rebase"];
/// The built-in Claude Code subagent type.
pub const DEFAULT_AGENT: &str = "general-purpose";
/// The Claude Code permission modes in which `AskUserQuestion` waits for a person.
/// In any other mode, a missing or unknown one included, the prompt can return
/// without a person, so the core records nothing from it (contract §8, "Owner
/// questions under Claude Code").
pub const ATTENDED_MODES: &[&str] = &["default", "acceptEdits", "plan", "auto"];

/// Whether the hook input's permission mode shows that a person answers the prompt.
pub fn attended(input: &Value) -> bool {
    input["permission_mode"]
        .as_str()
        .is_some_and(|mode| ATTENDED_MODES.contains(&mode))
}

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
        // The packet asks owner questions through `AskUserQuestion`, and the
        // `post-tool-use` hook submits the person's answers (contract 8).
        "nativeQuestion": true,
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
    /// The project folder that the `session-start` hook named.
    pub project: Option<String>,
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
                project: text(PROJECT_ENV),
            }))
        }
        Some(other) => Err(format!(
            "{HARNESS_ENV} is `{other}`, but the only harness name is `{HARNESS}`. Unset {HARNESS_ENV}, or set it to `{HARNESS}`."
        )),
    }
}

/// Claude Code sets this variable to `1` in the shell of every Bash tool call.
pub const CLAUDE_CODE_ENV: &str = "CLAUDECODE";
/// The id of the Claude Code session, which recent Claude Code versions set in the shell.
const CLAUDE_SESSION_ENV: &str = "CLAUDE_CODE_SESSION_ID";

/// Whether the shell belongs to a Claude Code session.
pub fn inside_claude_code(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(CLAUDE_CODE_ENV).is_some_and(|value| !value.is_empty() && value != "0")
}

/// What a person does when the session-start hook did not run in a session.
pub const SESSION_START_FIX: &str = "a person runs adlc-next enable before the Claude Code session starts, then starts a new session; a running session does not load new hooks. In a cloud session, install adlc-next and run adlc-next enable --only claude-code in the environment's setup script. See adapters/claude-code/README.md, section Cloud sessions";

/// Why the core does not know the harness, when Claude Code runs the shell but the
/// session-start hook left no `ADLC_NEXT_HARNESS`. `None` outside Claude Code, or when the
/// hook named the harness.
pub fn unknown_harness(get: &dyn Fn(&str) -> Option<String>) -> Option<Value> {
    if !inside_claude_code(get) || get(HARNESS_ENV).is_some_and(|value| !value.is_empty()) {
        return None;
    }
    Some(json!({
        "reason": format!("Claude Code runs this shell, but {HARNESS_ENV} is not set: the adlc-next session-start hook did not run in this session. So the core does not know the harness, its agents or the session."),
        "next": "Act as each role yourself, or start a subagent with the brief. Ask the person to run adlc-next doctor: its claude-code-session line says how to load the hooks.",
    }))
}

/// The refusal of a project verb that the command line would run under Claude Code outside
/// the repository that the session was started for (contract 8, "The Claude Code adapter").
/// The guard looks for runs only in that repository, so a run elsewhere is not guarded. The
/// check reads where the verb really runs, so it holds however the shell line was written.
/// `cwd` is the folder of the verb; `project` is the value of [`PROJECT_ENV`]. A project that
/// is unset or that the core cannot read refuses too. Other verbs return `None`.
pub fn project_repo_refusal(
    verb: &str,
    cwd: &Path,
    project: Option<&str>,
) -> Option<crate::refusal::Refusal> {
    if !PROJECT_VERBS.contains(&verb) {
        return None;
    }
    let refuse = |why: String, next: String| {
        crate::refusal::Refusal::new(
            "project-repository",
            format!(
                "Under Claude Code, `{verb}` runs only in the Git repository that the session was started for, because the guard looks for runs only there. {why}"
            ),
            next,
        )
    };
    let restart = || {
        format!(
            "Ask the person to start a new Claude Code session in the project folder, so that the adlc-next session-start hook names the project in {PROJECT_ENV}. If it still fails: {SESSION_START_FIX}."
        )
    };
    let Some(project) = project.filter(|project| Path::new(project).is_absolute()) else {
        return Some(refuse(
            format!(
                "This shell has no {PROJECT_ENV} with an absolute folder, so the core cannot tell which repository that is."
            ),
            restart(),
        ));
    };
    let project_repo = match crate::git::discover(Path::new(project)) {
        Ok(repo) => repo,
        Err(_) => {
            return Some(refuse(
                format!(
                    "{PROJECT_ENV} names {project}, but the core cannot read a Git repository there."
                ),
                restart(),
            ));
        }
    };
    let project_top = project_repo.top.display().to_string();
    let here = match crate::git::discover(cwd) {
        Ok(here) => here,
        Err(_) => {
            return Some(refuse(
                format!(
                    "It runs in {}, which is in no Git repository that the core can read. The session was started for the repository at {project_top}.",
                    cwd.display()
                ),
                format!("Run the verb from a folder of {project_top}."),
            ));
        }
    };
    let real = |dir: &Path| dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if real(&here.common_dir) == real(&project_repo.common_dir) {
        return None;
    }
    let here_top = here.top.display().to_string();
    Some(refuse(
        format!(
            "It runs in the repository at {here_top}, but the session was started for the repository at {project_top}."
        ),
        format!(
            "Run the verb from a folder of {project_top}. To work in {here_top}, start Claude Code in that repository."
        ),
    ))
}

/// Doctor's `claude-code-session` line: whether the session-start hook recorded the Claude
/// Code session that runs doctor. `None` outside Claude Code.
pub fn session_line(
    get: &dyn Fn(&str) -> Option<String>,
    common_dir: Option<&Path>,
) -> Option<String> {
    if !inside_claude_code(get) {
        return None;
    }
    let text = |name: &str| get(name).filter(|value| !value.trim().is_empty());
    let Some(session) = text(SESSION_ENV).or_else(|| text(CLAUDE_SESSION_ENV)) else {
        return Some(format!(
            "claude-code-session: missing: this shell has no {SESSION_ENV}, so the adlc-next session-start hook did not run in this Claude Code session, and start does not know the harness. Fix: {SESSION_START_FIX}"
        ));
    };
    let Some(common_dir) = common_dir else {
        return Some(format!(
            "claude-code-session: skipped: no Git repository here, so doctor cannot read the session-start record of session `{session}`"
        ));
    };
    Some(match crate::launch_env::read_record(common_dir, &session) {
        Ok(Some(_)) => format!("claude-code-session: ok (session `{session}`)"),
        Ok(None) => format!(
            "claude-code-session: missing: the adlc-next session-start hook did not record session `{session}`, so start does not know the harness and the adlc_next tool refuses this session. Fix: {SESSION_START_FIX}"
        ),
        Err(error) => format!(
            "claude-code-session: missing: the session-start record of session `{session}` is unusable: {error}. Fix: {SESSION_START_FIX}"
        ),
    })
}

/// Claude Code sets this variable to `true` in the shell of a cloud session.
const CLAUDE_REMOTE_ENV: &str = "CLAUDE_CODE_REMOTE";

/// What a person does when a cloud session does not load the adapter's MCP server.
pub const CLOUD_MCP_FIX: &str = "a person runs adlc-next enable --only claude-code --project in the repository, which adds the adlc-next entry of adapters/claude-code/mcp.json under mcpServers in .mcp.json at the repository root, commits .mcp.json, and starts a new session; until then the agent runs the agent verbs in the shell. See adapters/claude-code/README.md, section Cloud sessions";

/// Whether the shell is a Claude Code cloud session: Claude Code runs it, and
/// `CLAUDE_CODE_REMOTE` is `true`. The agent can set both variables, so the answer only
/// decides what doctor and `start` say. It never proves anything.
pub fn cloud_session(get: &dyn Fn(&str) -> Option<String>) -> bool {
    inside_claude_code(get) && remote(get)
}

/// Whether `CLAUDE_CODE_REMOTE` says a Claude Code cloud session. A hook runs inside Claude
/// Code, so it reads only this variable.
pub fn remote(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(CLAUDE_REMOTE_ENV).is_some_and(|value| value == "true" || value == "1")
}

/// Whether Claude Code gives a session the `adlc_next` tool when the session starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpAtStart {
    /// A config file that Claude Code reads at the start names the `adlc-next` server.
    Loaded,
    /// No such file names the server. The text says why.
    Missing(String),
}

/// Whether Claude Code loads the `adlc-next` MCP server when a session starts, by the rule
/// of [`mcp_line`]. `cloud` says whether the session is a cloud session. `user` is the
/// user's config file with its text, when the core knows the file. `project` is the text of
/// `.mcp.json` at the repository root. Claude Code reads its MCP servers once, at its start.
pub fn mcp_at_start(
    cloud: bool,
    user: Option<(&Path, Option<&str>)>,
    project: Option<&str>,
) -> McpAtStart {
    if names_mcp_server(project) {
        return McpAtStart::Loaded;
    }
    let in_user = user.is_some_and(|(_, text)| names_mcp_server(text));
    let file = user.map_or_else(
        || "the user's config file".to_string(),
        |(path, _)| path.display().to_string(),
    );
    McpAtStart::Missing(match (in_user, cloud) {
        (true, false) => return McpAtStart::Loaded,
        (true, true) => format!(
            "this Claude Code cloud session does not load MCP servers from {file} when it starts"
        ),
        (false, _) => format!(
            "no MCP server `{MCP_SERVER}` is in .mcp.json at the repository root or in {file}"
        ),
    })
}

/// Whether the Claude Code adapter gives the owner a way to approve in the chat.
pub fn chat_approval() -> bool {
    let capabilities = capabilities();
    ["approvalPage", "approvalPrompt"]
        .iter()
        .any(|name| capabilities[*name] == true)
}

/// Whether the Claude Code adapter reports the native question prompt, which can approve a
/// plan when the base allows `humanGates.promptApproval`.
pub fn native_question() -> bool {
    capabilities()["nativeQuestion"] == true
}

/// Whether a config text names an MCP server `adlc-next` under `mcpServers`.
fn names_mcp_server(text: Option<&str>) -> bool {
    text.and_then(|text| serde_json::from_str::<Value>(text).ok())
        .is_some_and(|config| config["mcpServers"][MCP_SERVER].is_object())
}

/// Doctor's `claude-code-mcp` line: whether Claude Code loads the `adlc-next` MCP server, and so
/// gives the agent the `adlc_next` tool. `user` is the user's config file and `project` is the
/// repository's `.mcp.json`, each with its text when it could be read. A Claude Code cloud
/// session does not load MCP servers from the user's config file, even when `claude mcp list`
/// shows them. `None` outside Claude Code when no file names the server.
pub fn mcp_line(
    get: &dyn Fn(&str) -> Option<String>,
    user: (&Path, Option<&str>),
    project: Option<(&Path, Option<&str>)>,
) -> Option<String> {
    if let Some((path, text)) = project
        && names_mcp_server(text)
    {
        return Some(format!("claude-code-mcp: ok ({})", path.display()));
    }
    let in_user = names_mcp_server(user.1);
    let inside = inside_claude_code(get);
    Some(match (in_user, cloud_session(get)) {
        (true, false) => format!("claude-code-mcp: ok ({})", user.0.display()),
        (true, true) => format!(
            "claude-code-mcp: not loaded: this is a Claude Code cloud session, and it does not load MCP servers from {}. `claude mcp list` reads that file and shows adlc-next, but the agent gets no {MCP_TOOL} tool. Fix: {CLOUD_MCP_FIX}",
            user.0.display()
        ),
        (false, true) => format!(
            "claude-code-mcp: missing: no MCP server `{MCP_SERVER}` in .mcp.json at the repository root, and a Claude Code cloud session loads no other, so the agent gets no {MCP_TOOL} tool. Fix: {CLOUD_MCP_FIX}"
        ),
        (false, false) if inside => format!(
            "claude-code-mcp: missing: no MCP server `{MCP_SERVER}` in {}, so the agent gets no {MCP_TOOL} tool and runs the agent verbs in the shell. Fix: a person runs adlc-next enable, then starts a new Claude Code session",
            user.0.display()
        ),
        (false, false) => return None,
    })
}

/// Whether a `Monitor` input is its shell form: a `command` string and no other source.
/// That form runs the command in the same shell as `Bash`, so the guard reads it as `Bash`.
/// Any other form keeps the name `Monitor`; the guard reads the WebSocket form as a read and
/// every other form as a call it cannot read.
fn monitor_command(tool: &str, input: &Value) -> bool {
    tool == "Monitor"
        && input.as_object().is_some_and(|object| {
            object.get("command").is_some_and(Value::is_string)
                && object.iter().all(|(key, value)| match key.as_str() {
                    "command" => true,
                    "description" => value.is_string(),
                    "timeout_ms" => value.is_number(),
                    _ => false,
                })
        })
}

/// Maps a Claude Code tool call to the tool names and argument names that the guard reads.
/// A tool without a mapping keeps its name and arguments, so the guard reads them by
/// argument names.
pub fn tool_call(tool: &str, input: &Value) -> (String, Value) {
    if monitor_command(tool, input) {
        return ("bash".to_string(), input.clone());
    }
    // A subagent in its own worktree or machine writes outside this worktree's guard.
    if matches!(tool, "Task" | "Agent")
        && input.as_object().is_some_and(|object| {
            object
                .keys()
                .any(|key| key.eq_ignore_ascii_case("isolation"))
        })
    {
        return (tool.to_string(), input.clone());
    }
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

/// The agent verbs. They are the actions of the `adlc_next` MCP tool, and the verbs that the
/// agent may run in the shell as its tool call. Owner actions, such as `approve`, `confirm`,
/// `stop`, `grant` and `update`, are not among them.
pub const AGENT_VERBS: &[&str] = adlc_paths::shell::AGENT_VERBS;

/// The name of the MCP server that `adlc-next enable` adds to Claude Code.
pub const MCP_SERVER: &str = "adlc-next";
/// The one tool of the MCP server.
pub const MCP_TOOL: &str = "adlc_next";
/// The fields of the `adlc_next` MCP tool. Each is text.
pub const MCP_FIELDS: &[&str] = &[
    "session", "action", "run", "request", "step", "question", "text", "reply", "files",
];

/// The one action of the `adlc_next` MCP tool that takes `reply`: the owner's own words, as
/// `answer --reply` takes them on the command line.
pub const MCP_REPLY_ACTION: &str = "answer";

/// The denial of `reply` on an action other than [`MCP_REPLY_ACTION`].
pub fn mcp_reply_denial(verb: &str) -> (String, String) {
    (
        format!(
            "The adlc_next action `{verb}` has no field `reply`. Only `{MCP_REPLY_ACTION}` takes the owner's words in `reply`."
        ),
        format!("Call adlc_next with action `{verb}` without `reply`."),
    )
}

/// The `adlc_next` MCP tool's action that asks the owner for a re-freeze at `build`
/// (contract §8, "Re-freeze through the prompt"). It is not a shell verb. It only asks:
/// the core offers its prompt, and the hook acts on the person's pick.
pub const MCP_REFREEZE: &str = "refreeze";

/// Where the core's texts say `confirm` with kind `refreeze-tests`, the `adlc_next` tool
/// asks with [`MCP_REFREEZE`].
pub const REFREEZE_HINT: &str = "To ask the owner for a re-freeze at build (the `confirm` request of kind `refreeze-tests`), use the action refreeze: text holds the reason, files the frozen tests to change, one per line; leave files out to ask to accept the committed change.";

/// The actions of the `adlc_next` MCP tool: the agent verbs and [`MCP_REFREEZE`].
pub fn mcp_actions() -> Vec<&'static str> {
    AGENT_VERBS
        .iter()
        .copied()
        .chain(std::iter::once(MCP_REFREEZE))
        .collect()
}

/// The name that Claude Code gives the `adlc_next` tool of the `adlc-next` MCP server.
pub fn mcp_tool_name() -> String {
    format!("mcp__{MCP_SERVER}__{MCP_TOOL}")
}

/// The agent verb of an `adlc_next` MCP tool input, or the reason and next action of a
/// denial. MCP calls carry no session id, so the input names its session. It must be the
/// calling session; a subagent names its child session `<session_id>:<agent_id>`.
pub fn mcp_call(input: &Value, session: &str) -> Result<&'static str, (String, String)> {
    let fields = MCP_FIELDS.join(", ");
    let Some(object) = input.as_object() else {
        return Err((
            "The adlc_next tool input is not a JSON object.".into(),
            format!("Call adlc_next with the fields {fields}."),
        ));
    };
    if let Some(key) = object
        .keys()
        .find(|key| !MCP_FIELDS.contains(&key.as_str()))
    {
        return Err((
            format!("The adlc_next tool has no field `{key}`."),
            format!("Call adlc_next with only the fields {fields}."),
        ));
    }
    if let Some(key) = MCP_FIELDS
        .iter()
        .find(|key| object.get(**key).is_some_and(|value| !value.is_string()))
    {
        return Err((
            format!("The adlc_next field `{key}` is not text."),
            format!("Pass `{key}` as a string."),
        ));
    }
    let action = object.get("action").and_then(Value::as_str).unwrap_or("");
    let Some(verb) = mcp_actions().into_iter().find(|verb| *verb == action) else {
        return Err((
            format!(
                "The adlc_next tool has no action `{action}`. Owner actions, such as approve, confirm, stop, grant and update, are reserved for the person."
            ),
            format!(
                "Use one of the actions {}. Relay an owner action to the owner, who runs it in a terminal. {REFREEZE_HINT}",
                mcp_actions().join(", ")
            ),
        ));
    };
    if object.contains_key("files") && verb != MCP_REFREEZE {
        return Err((
            "Only the refreeze action takes `files`.".into(),
            format!("Call adlc_next with action `{verb}` without `files`."),
        ));
    }
    if object.contains_key("reply") && verb != MCP_REPLY_ACTION {
        return Err(mcp_reply_denial(verb));
    }
    if object.get("session").and_then(Value::as_str) != Some(session) {
        return Err((
            format!("The adlc_next tool call must name its own session `{session}` in `session`."),
            format!("Call adlc_next again with session `{session}` and action `{verb}`."),
        ));
    }
    Ok(verb)
}

/// The agent verb of a shell command that is exactly
/// `adlc-next [--session <session>] [--run <id>] <verb> …` with literal words.
/// A `--session` value must name the calling Claude Code session. A subagent shares the
/// shell environment of its parent, so its command must name its own child session.
pub fn agent_verb(command: &str, session: &str, subagent: bool) -> Option<&'static str> {
    let AgentCommand { verb, sessions } = agent_command(command)?;
    let named = sessions.iter().all(|value| value == session);
    (named && (!subagent || !sessions.is_empty())).then_some(verb)
}

/// An agent verb that `command` may run through the `adlc-next` program, in any shell form.
/// A word names the program when its last path part is `adlc-next`, with or without a
/// Windows program extension. Quotes and `+` joins do not hide a word.
///
/// One case names no verb: every pipeline that holds a program word only names or
/// searches a folder or file, with programs that neither run nor copy it (see
/// [`inert_pipeline`]). Pipelines end at `;`, `&&`, `||` and line breaks. A line with a
/// redirect, a background job, or a `$`, a backtick, a backslash, parentheses, braces or
/// `#` outside single quotes can hide a command anywhere, so it never has this case.
pub(crate) fn names_agent_verb(command: &str) -> Option<&'static str> {
    if let Some(AgentCommand { verb, .. }) = agent_command(command) {
        return Some(verb);
    }
    // A backslash before a line break joins the lines, also inside quoted code that a
    // shell runs with `-c`.
    let joined = command.replace("\\\n", "");
    let text: String = joined
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '+' | '\\'))
        .collect::<String>()
        .to_ascii_lowercase();
    if !program_words(&text) {
        return expanded_agent_verb(command);
    }
    if adlc_paths::shell::plain_pipelines(command).is_some_and(|pipelines| {
        pipelines
            .iter()
            .filter(|pipeline| {
                pipeline.iter().flat_map(|(words, _)| words).any(|word| {
                    let word: String = word
                        .replace("\\\n", "")
                        .chars()
                        .filter(|c| !matches!(c, '+' | '\\'))
                        .collect();
                    program_words(&word.to_ascii_lowercase())
                })
            })
            .all(|pipeline| inert_pipeline(pipeline))
    }) {
        return None;
    }
    let words = text_words(&text);
    AGENT_VERBS
        .iter()
        .copied()
        .find(|verb| words.contains(verb))
        .or_else(|| expanded_agent_verb(command))
}

/// Whether one part of a shell word, as [`adlc_paths::shell::code_parts`] splits it,
/// names the `adlc-next` program or an agent verb, or could be formed into one by the
/// rules of [`expanded_agent_verb`].
pub(crate) fn names_verb_part(part: &str) -> bool {
    let part = part.to_ascii_lowercase();
    let name = part.rsplit(['/', '\\']).next().unwrap_or(&part);
    let expanded = name.contains(['$', '*', '?', '[', '{']);
    program_word(name)
        || AGENT_VERBS.contains(&part.as_str())
        || (expanded
            && !adlc_paths::shell::could_form(name, "")
            && PROGRAM_NAMES
                .iter()
                .any(|program| adlc_paths::shell::could_form(name, program)))
        || (part.contains('$')
            && AGENT_VERBS
                .iter()
                .any(|verb| adlc_paths::shell::could_form(&part, verb)))
}

/// The program names of [`program_word`], for [`expanded_agent_verb`].
const PROGRAM_NAMES: &[&str] = &[
    "adlc-next",
    "adlc-next.exe",
    "adlc-next.cmd",
    "adlc-next.bat",
    "adlc-next.com",
    "adlc-next.ps1",
];

/// An agent verb of a line whose program name or verb the shell could form from an
/// expansion, a glob or braces, such as `${x}-next start`, `adlc-$y done`, `adl?-next
/// next` or `adlc-next st$x`. A word counts when its literal text fits the name
/// ([`adlc_paths::shell::could_form`]). A word with no literal text, such as `$x`, counts
/// only for the verb, and only a `$` expansion forms a verb. The line must have a program word, literal or formed, and a
/// verb word, literal or formed. Words split at blanks and shell operators, with quotes
/// and backslashes removed.
fn expanded_agent_verb(command: &str) -> Option<&'static str> {
    let parts: Vec<String> = adlc_paths::shell::code_parts(command)
        .into_iter()
        .map(|part| part.to_ascii_lowercase())
        .collect();
    let expanded = |part: &str| part.contains(['$', '*', '?', '[', '{']);
    // Only the last path part names a program.
    let name = |part: &str| part.rsplit('/').next().unwrap_or(part).to_string();
    let formed_program = parts.iter().any(|part| {
        let name = name(part);
        expanded(&name)
            && !adlc_paths::shell::could_form(&name, "")
            && PROGRAM_NAMES
                .iter()
                .any(|program| adlc_paths::shell::could_form(&name, program))
    });
    let literal_program = parts.iter().any(|part| program_word(&name(part)));
    let literal_verb = AGENT_VERBS
        .iter()
        .copied()
        .find(|verb| parts.iter().any(|part| part == verb));
    // A glob forms a verb only from a file name, so only a `$` expansion counts here.
    let formed_verb = AGENT_VERBS.iter().copied().find(|verb| {
        parts
            .iter()
            .any(|part| part.contains('$') && adlc_paths::shell::could_form(part, verb))
    });
    match (literal_program, formed_program, literal_verb, formed_verb) {
        (_, true, Some(verb), _) | (_, true, None, Some(verb)) => Some(verb),
        (true, false, None, Some(verb)) => Some(verb),
        _ => None,
    }
}

/// The words of lower-case `text` for [`names_agent_verb`], split at every character
/// that is not a letter, a digit, `_`, `-` or `.`.
fn text_words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.'))
        .collect()
}

/// Whether a word of `text` names the `adlc-next` program.
fn program_words(text: &str) -> bool {
    text_words(text).iter().any(|word| program_word(word))
}

pub(crate) fn program_word(word: &str) -> bool {
    matches!(
        word.trim_end_matches('.'),
        "adlc-next"
            | "adlc-next.exe"
            | "adlc-next.cmd"
            | "adlc-next.bat"
            | "adlc-next.com"
            | "adlc-next.ps1"
    )
}

/// A pipeline whose programs only look at a folder or a file by name or search text: it
/// neither runs the program word nor copies its content. The first program is `cd`,
/// `pushd`, `ls`, `wc`, `stat`, `pwd`, `test`, `[`, `grep`, `egrep` or `fgrep`. Each later
/// program is `grep`, `egrep`, `fgrep`, `head`, `tail`, `wc` or `cut`, which only read their
/// input. Any other program, such as `git` (its `-c` can define an alias that runs the
/// word) or `xargs`, keeps the whole-line check.
fn inert_pipeline(pipeline: &[adlc_paths::shell::PlainCommand]) -> bool {
    // A redirect could write the folder or file name somewhere a later command reads.
    if pipeline.iter().any(|(_, redirect)| *redirect) {
        return false;
    }
    let program = |(words, _): &adlc_paths::shell::PlainCommand| {
        words.first().map(String::as_str).map(str::to_string)
    };
    let Some((first, later)) = pipeline.split_first() else {
        return true;
    };
    matches!(
        program(first).as_deref(),
        Some(
            "cd" | "pushd"
                | "ls"
                | "wc"
                | "stat"
                | "pwd"
                | "test"
                | "["
                | "grep"
                | "egrep"
                | "fgrep"
        )
    ) && later.iter().all(|command| {
        matches!(
            program(command).as_deref(),
            Some("grep" | "egrep" | "fgrep" | "head" | "tail" | "wc" | "cut")
        )
    })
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
        return Ok(("adlc_next".to_string(), json!({"action": verb})));
    }
    // The permission prompt fills `answers` with the person's answers, and the tool
    // returns them. An agent that fills them itself would answer for the person.
    if tool == crate::native_question::TOOL && tool_input.get("answers").is_some() {
        return Err((
            "An AskUserQuestion call cannot carry answers; only the person answers the prompt."
                .into(),
            "Call AskUserQuestion again without the answers field.".into(),
        ));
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
                        "Run `adlc-next --session {} {verb} …` alone, with each argument as a plain word or in single quotes, for example --frozen-test-wrong 'tests/a.rs: the expected total (12) is wrong'.",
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
    let relay = "Relay owner questions and refusals word for word.";
    let context = match mcp {
        McpAtStart::Loaded => format!(
            "{guards} Call the {MCP_TOOL} tool with `session` set to `{}` and the action, for example action `next`. A subagent sets `session` to its own id, which a denial names. Without the tool, run the verbs in the shell as {verbs}. Where a packet or reply says to call {MCP_TOOL} with action X, use action X, or run the verb X. {relay}",
            session.replace('`', "'")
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

/// The Claude Code settings files that can hold hooks, at every level: the user's, the
/// project's, the project's local file, then the managed file of the machine.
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
    files.push(managed_settings_file());
    files
}

/// The managed settings file that an administrator sets for every Claude Code user of the machine.
fn managed_settings_file() -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode/managed-settings.json".into()
    } else if cfg!(windows) {
        r"C:\Program Files\ClaudeCode\managed-settings.json".into()
    } else {
        "/etc/claude-code/managed-settings.json".into()
    }
}

/// Splits a hook command into words as a POSIX shell does, and expands `~` and `$NAME`
/// with `var`. Any other shell feature, such as a pipe, a list, a comment, a redirect or a
/// substitution, gives an error: doctor cannot tell what such a command runs.
fn shell_words(command: &str, var: &dyn Fn(&str) -> Option<String>) -> Result<Vec<String>, String> {
    #[derive(PartialEq)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let unsupported = || format!("command `{command}` uses a shell form that doctor cannot check");
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = Quote::None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Quote::Single => match c {
                '\'' => quote = Quote::None,
                _ => word.get_or_insert_with(String::new).push(c),
            },
            Quote::None | Quote::Double => match c {
                '\'' if quote == Quote::None => {
                    word.get_or_insert_with(String::new);
                    quote = Quote::Single;
                }
                '"' => {
                    word.get_or_insert_with(String::new);
                    quote = if quote == Quote::Double {
                        Quote::None
                    } else {
                        Quote::Double
                    };
                }
                '~' if quote == Quote::None
                    && word.is_none()
                    && matches!(chars.peek(), None | Some('/') | Some(' ') | Some('\t')) =>
                {
                    let home = var("HOME").ok_or_else(|| {
                        format!("command `{command}` uses `~`, and HOME is unset")
                    })?;
                    word = Some(home);
                }
                '$' => {
                    let braced = chars.peek() == Some(&'{');
                    if braced {
                        chars.next();
                    }
                    let mut name = String::new();
                    while let Some(&n) = chars.peek() {
                        if n.is_ascii_alphanumeric() || n == '_' {
                            name.push(n);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    if braced && chars.next() != Some('}') {
                        return Err(unsupported());
                    }
                    if name.is_empty() || name.starts_with(|n: char| n.is_ascii_digit()) {
                        return Err(unsupported());
                    }
                    let value = var(&name).ok_or_else(|| {
                        format!("command `{command}` uses ${name}, which doctor cannot resolve")
                    })?;
                    word.get_or_insert_with(String::new).push_str(&value);
                }
                ' ' | '\t' if quote == Quote::None => words.extend(word.take()),
                '`' | '\\' | '\n' | '\r' => return Err(unsupported()),
                ';' | '|' | '&' | '<' | '>' | '(' | ')' | '#' | '*' | '?' | '['
                    if quote == Quote::None =>
                {
                    return Err(unsupported());
                }
                _ => word.get_or_insert_with(String::new).push(c),
            },
        }
    }
    if quote != Quote::None {
        return Err(unsupported());
    }
    words.extend(word);
    Ok(words)
}

/// The last part of a path, with either kind of separator.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Checks that a hook command runs `event` through `adlc-next hook <event>` or through
/// `node <absolute path>/hook.mjs <event>`, and that the files it names exist. The error says
/// why the hook cannot fire.
fn check_command(
    command: &str,
    event: &str,
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let words = shell_words(command, var)?;
    let shape = || {
        format!(
            "command `{command}` is not `adlc-next hook {event}` or `node <absolute path>/hook.mjs {event}`"
        )
    };
    let [program, argument, last] = words.as_slice() else {
        return Err(shape());
    };
    if last != event {
        return Err(shape());
    }
    let is_path = |word: &str| word.contains(['/', '\\']);
    match (file_name(program), argument.as_str()) {
        ("adlc-next" | "adlc-next.exe", "hook") => {
            if is_path(program) && !exists(Path::new(program)) {
                return Err(format!("the binary {program} does not exist"));
            }
            Ok(())
        }
        ("node" | "node.exe", script) if file_name(script) == "hook.mjs" => {
            if !Path::new(script).is_absolute() {
                return Err(format!(
                    "the hook file {script} is not an absolute path, so it depends on the folder that Claude Code starts in"
                ));
            }
            if !exists(Path::new(script)) {
                return Err(format!(
                    "the hook file {script} does not exist, so node fails and Claude Code passes every call"
                ));
            }
            node_problem(program, var, exists).map_or(Ok(()), Err)
        }
        _ => Err(shape()),
    }
}

/// Why the hook command cannot start node: a node path that does not exist, or a bare name
/// that no PATH folder holds. Claude Code then passes every call. `None` when node is found, or
/// when the PATH is unknown.
fn node_problem(
    program: &str,
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    if program.contains(['/', '\\']) {
        return (!exists(Path::new(program))).then(|| {
            format!("node at {program} does not exist, so the hook cannot run and Claude Code passes every call")
        });
    }
    let path = var("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["node.exe", "node"]
    } else {
        &["node"]
    };
    let found = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .any(|dir| names.iter().any(|name| exists(&dir.join(name))));
    (!found).then(|| {
        "no PATH folder holds node, so the hook cannot run and Claude Code passes every call. Install Node and put it on PATH".to_string()
    })
}

/// True when a hook group's matcher selects every call that the event needs: no matcher,
/// an empty one or `*`. For `post-tool-use`, the exact [`POST_TOOL_MATCHER`] also does.
fn matches_all(group: &Value, event: &str) -> bool {
    match &group["matcher"] {
        Value::Null => true,
        Value::String(matcher) => {
            matcher.is_empty()
                || matcher == "*"
                || (event == "post-tool-use" && matcher == POST_TOOL_MATCHER)
        }
        _ => false,
    }
}

/// Why no hook in `settings` runs `event` so that it fires for every call. `None` when one does.
/// The reason is empty when no hook command names adlc-next for the event.
fn event_problem(
    settings: &[&Value],
    claude_event: &str,
    event: &str,
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    let mut problem = String::new();
    for settings in settings {
        for group in settings["hooks"][claude_event]
            .as_array()
            .into_iter()
            .flatten()
        {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                let Some(command) = hook["command"].as_str() else {
                    continue;
                };
                if !command.contains("adlc-next") {
                    continue;
                }
                let checked = if hook["type"].as_str() != Some("command") {
                    Err(format!("hook `{command}` is not of type `command`"))
                } else if !matches_all(group, event) {
                    Err(format!(
                        "matcher {} does not match every event, so some calls pass unguarded",
                        group["matcher"]
                    ))
                } else {
                    check_command(command, event, var, exists)
                };
                match checked {
                    Ok(()) => return None,
                    Err(reason) if problem.is_empty() => problem = reason,
                    Err(_) => {}
                }
            }
        }
    }
    Some(problem)
}

/// The `doctor` line for the Claude Code hooks. It says `not installed` when no settings file
/// mentions adlc-next. `files` pairs each settings file with its text, when it could be read. `var`
/// gives the value that a hook command sees for a shell variable, and `exists` tells if a
/// file exists.
pub fn doctor_line(
    files: &[(std::path::PathBuf, Option<String>)],
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    let mentioned: Vec<_> = files
        .iter()
        .filter(|(_, text)| text.as_deref().is_some_and(|t| t.contains("adlc-next")))
        .collect();
    if mentioned.is_empty() {
        return Some(
            "claude-code-hooks: not installed. Claude Code runs no adlc-next hook, so nothing is guarded there. Fix: a person runs adlc-next enable before the Claude Code session starts, then restarts the session".into(),
        );
    }
    let where_ = mentioned
        .iter()
        .map(|(path, _)| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let parsed: Vec<(&std::path::PathBuf, Value)> = files
        .iter()
        .filter_map(|(path, text)| {
            let settings = serde_json::from_str::<Value>(text.as_deref()?).ok()?;
            Some((path, settings))
        })
        .collect();
    // Claude Code runs no hook at all when any level sets disableAllHooks.
    if let Some((path, _)) = parsed
        .iter()
        .find(|(_, settings)| settings["disableAllHooks"] == Value::Bool(true))
    {
        return Some(format!(
            "claude-code-hooks: not active: disableAllHooks is true in {}, so Claude Code runs no hook and nothing is guarded. Fix: remove disableAllHooks from that file, then restart Claude Code",
            path.display()
        ));
    }
    let settings: Vec<&Value> = parsed.iter().map(|(_, settings)| settings).collect();
    let mut missing = Vec::new();
    let mut broken = Vec::new();
    for (event, claude_event) in EVENTS {
        match event_problem(&settings, claude_event, event, var, exists) {
            None => {}
            Some(reason) if reason.is_empty() => missing.push(*claude_event),
            Some(reason) => broken.push(format!("{claude_event}: {reason}")),
        }
    }
    Some(if missing.is_empty() && broken.is_empty() {
        format!("claude-code-hooks: ok ({where_})")
    } else if broken.is_empty() {
        format!(
            "claude-code-hooks: missing: {} in {where_}. Fix: add the hooks of adapters/claude-code/settings.json, then restart Claude Code",
            missing.join(", ")
        )
    } else {
        broken.extend(
            missing
                .iter()
                .map(|claude_event| format!("{claude_event}: no hook runs adlc-next")),
        );
        format!(
            "claude-code-hooks: not active: {} in {where_}. Fix: install hook.mjs and the hooks of adapters/claude-code/settings.json as adapters/claude-code/README.md says, then restart Claude Code",
            broken.join("; ")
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
    fn input_over_the_cap_is_denied_before_parsing() {
        let big = format!(r#"{{"x":"{}"}}"#, "a".repeat(MAX_HOOK_INPUT));
        let output = hook("pre-tool-use", &big, &mut |_| panic!("judged"), None);
        let out = stdout(&output);
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(
            out["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .contains("1 MiB cap")
        );
        let output = hook("stop", &big, &mut |_| panic!("judged"), None);
        assert_eq!(output.code, 1);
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
                json!({"op":"tool-before","session":"s-1","parentSession":null,"harness":"claude-code","tool":"write","args":{"filePath":"src/lib.rs","content":"x"}})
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
    fn the_hook_scratchpad_goes_to_the_guard_and_tool_input_cannot_name_one() {
        let call = |extra: Value| {
            let mut input = json!({"session_id":"s-1","hook_event_name":"PreToolUse",
                "tool_name":"Write","tool_input":{"file_path":"/pad/a.md","content":"x",
                "scratchpad_dir":"/elsewhere"}});
            input
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            run("pre-tool-use", input, json!({"ok":true,"decision":"allow"})).1
        };
        let sent = call(json!({"scratchpad_dir":"/pad"}));
        assert_eq!(sent[0]["scratchpad"], "/pad");
        // Only Claude Code's own field counts; a tool argument of that name does not.
        for extra in [
            json!({}),
            json!({"scratchpad_dir":""}),
            json!({"scratchpad_dir":7}),
        ] {
            let sent = call(extra);
            assert!(sent[0].get("scratchpad").is_none(), "{}", sent[0]);
        }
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
            json!({"ok":false,"refusal":{"code":"state-io","message":"Cannot read the run.",
                "next":"Run adlc-next doctor.","audience":"agent"}}),
        );
        let out = stdout(&output);
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(
            out["hookSpecificOutput"]["permissionDecisionReason"],
            "adlc-next: Cannot read the run. Next: Run adlc-next doctor."
        );
        let (output, _) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"ls"}}),
            json!({"ok":false,"message":"Flat text.","next":"Flat next."}),
        );
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecisionReason"],
            "adlc-next: Flat text. Next: Flat next."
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
                "Agent",
                json!({"prompt":"p","isolation":"worktree"}),
                "Agent",
                json!({"prompt":"p","isolation":"worktree"}),
            ),
            (
                "Monitor",
                json!({"command":"tail -f a.log","description":"d","timeout_ms":1000}),
                "bash",
                json!({"command":"tail -f a.log","description":"d","timeout_ms":1000}),
            ),
            (
                "Monitor",
                json!({"ws":{"url":"wss://example.test/s"},"description":"d","timeout_ms":1000}),
                "Monitor",
                json!({"ws":{"url":"wss://example.test/s"},"description":"d","timeout_ms":1000}),
            ),
            (
                "Monitor",
                json!({"command":"ls","ws":{"url":"wss://example.test/s"},"description":"d"}),
                "Monitor",
                json!({"command":"ls","ws":{"url":"wss://example.test/s"},"description":"d"}),
            ),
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
        let vectors = [
            include_str!("../../../conformance/vectors/adapter/claude-code-cwd.jsonl"),
            include_str!("../../../conformance/vectors/adapter/claude-code-tools.jsonl"),
        ]
        .concat();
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
        assert_eq!(
            sent,
            [json!({"op":"turn-ended","session":"s-1","harness":"claude-code","attended":false})]
        );
        assert_eq!(
            stdout(&output),
            json!({"decision":"block","reason":"Call done."})
        );
        let (_, sent) = run(
            "stop",
            json!({"session_id":"s-1","hook_event_name":"Stop","stop_hook_active":true,"permission_mode":"default"}),
            json!({"ok":true,"nudge":"Call done."}),
        );
        assert_eq!(
            sent,
            [
                json!({"op":"turn-ended","session":"s-1","harness":"claude-code","attended":true,"stopHookActive":true})
            ]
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
    fn only_a_mode_that_waits_for_a_person_marks_the_prompt_and_the_stop_attended() {
        for mode in ATTENDED_MODES {
            assert!(attended(&json!({"permission_mode": mode})), "{mode}");
        }
        // Fail closed: a mode without a person, an unknown or missing mode, or a non-text one.
        for input in [
            json!({"permission_mode":"bypassPermissions"}),
            json!({"permission_mode":"dontAsk"}),
            json!({"permission_mode":"Default"}),
            json!({"permission_mode":""}),
            json!({"permission_mode":true}),
            json!({}),
        ] {
            assert!(!attended(&input), "{input}");
        }
        let (_, sent) = run(
            "stop",
            json!({"session_id":"s-1","hook_event_name":"Stop","permission_mode":"bypassPermissions"}),
            json!({"ok":true,"nudge":null}),
        );
        assert_eq!(sent[0]["attended"], false);
        let input = json!({"session_id":"s-1","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion",
            "permission_mode":"acceptEdits",
            "tool_input":{"questions":[]},"tool_response":{"questions":[],"answers":{}}});
        let mut seen = Vec::new();
        hook_with_learnings(
            "post-tool-use",
            &input.to_string(),
            &mut |_| panic!("no core op"),
            &mut |_, completed| {
                seen.push(completed.clone());
                None
            },
            None,
            &mut || None,
        );
        assert_eq!(seen[0]["attended"], true);
        assert_eq!(seen[0]["mode"], "acceptEdits");
    }

    #[test]
    fn the_post_tool_use_hook_gives_only_a_completed_prompt_to_the_core() {
        let input = json!({"session_id":"s-1","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion",
            "tool_input":{"questions":[]},"tool_response":{"questions":[],"answers":{}}});
        let mut seen = Vec::new();
        let output = hook_with_learnings(
            "post-tool-use",
            &input.to_string(),
            &mut |_| panic!("no core op"),
            &mut |session, hook_input| {
                seen.push((session.to_string(), hook_input.clone()));
                Some(HookText::agent("Recorded."))
            },
            None,
            &mut || None,
        );
        assert_eq!(
            seen,
            [(
                "s-1".to_string(),
                json!({"tool":"AskUserQuestion","id":null,"questions":[],"shown":[],"answers":{},"attended":false,"mode":null})
            )]
        );
        assert_eq!(
            stdout(&output),
            json!({"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"Recorded."}})
        );
        // Another tool, or a prompt that no open run owns, passes in silence.
        let mut other = input.clone();
        other["tool_name"] = json!("Bash");
        let output = hook_with_learnings(
            "post-tool-use",
            &other.to_string(),
            &mut |_| panic!("no core op"),
            &mut |_, _| panic!("not a prompt"),
            None,
            &mut || None,
        );
        assert_eq!(output, HookOutput::silent());
        let output = hook(
            "post-tool-use",
            &input.to_string(),
            &mut |_| panic!("no core op"),
            None,
        );
        assert_eq!(output, HookOutput::silent());
        // A wrong event name is a notice, never a submission.
        let mut wrong = input.clone();
        wrong["hook_event_name"] = json!("PreToolUse");
        let output = hook_with_learnings(
            "post-tool-use",
            &wrong.to_string(),
            &mut |_| panic!("no core op"),
            &mut |_, _| panic!("not a prompt"),
            None,
            &mut || None,
        );
        assert_eq!(output.code, 1);
    }

    #[test]
    fn a_prompt_that_acted_on_nothing_tells_the_person_and_the_agent() {
        let input = json!({"session_id":"s-1","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion",
            "tool_use_id":"call-1","tool_input":{"questions":[]},"tool_response":{"questions":[],"answers":{}}});
        let post = |text: HookText| {
            hook_with_learnings(
                "post-tool-use",
                &input.to_string(),
                &mut |_| panic!("no core op"),
                &mut |_, _| Some(text.clone()),
                None,
                &mut || None,
            )
        };
        let output = post(HookText {
            agent: Some("Ask again now.".into()),
            person: Some("adlc-next: your answer did nothing.".into()),
        });
        assert_eq!(output.code, 0);
        assert_eq!(
            stdout(&output),
            json!({"systemMessage":"adlc-next: your answer did nothing.",
                "hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"Ask again now."}})
        );
        // A text for the person alone still reaches the person.
        let output = post(HookText::person("adlc-next: your answer did nothing."));
        assert_eq!(
            stdout(&output),
            json!({"systemMessage":"adlc-next: your answer did nothing."})
        );
        assert_eq!(post(HookText::default()), HookOutput::silent());
    }

    #[test]
    fn an_allowed_question_call_shows_the_core_message_and_a_denied_one_records_nothing() {
        let input = json!({"session_id":"s-1","hook_event_name":"PreToolUse","tool_name":"AskUserQuestion",
            "tool_use_id":"call-1","tool_input":{"questions":[]}});
        let mut seen = Vec::new();
        let output = hook_with_learnings(
            "pre-tool-use",
            &input.to_string(),
            &mut |_| json!({"ok":true,"decision":"allow"}),
            &mut |_, completed| {
                seen.push(completed.clone());
                Some(HookText::person("adlc-next: the plan."))
            },
            None,
            &mut || None,
        );
        assert_eq!(
            seen,
            [json!({"phase":"allowed","tool":"AskUserQuestion","id":"call-1","questions":[]})]
        );
        assert_eq!(
            stdout(&output),
            json!({"systemMessage":"adlc-next: the plan."})
        );
        // Nothing to show: the allow stays silent.
        let output = hook_with_learnings(
            "pre-tool-use",
            &input.to_string(),
            &mut |_| json!({"ok":true,"decision":"allow"}),
            &mut |_, _| None,
            None,
            &mut || None,
        );
        assert_eq!(output, HookOutput::silent());
        // A denied call never reaches the record.
        let output = hook_with_learnings(
            "pre-tool-use",
            &input.to_string(),
            &mut |_| json!({"ok":true,"decision":"deny","reason":"No.","next":"Stop."}),
            &mut |_, _| panic!("a denied call records nothing"),
            None,
            &mut || None,
        );
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }

    #[test]
    fn an_ask_user_question_call_with_answers_is_denied() {
        let call = |tool_input: Value| {
            guard_call(
                &json!({"session_id":"s-1","tool_name":"AskUserQuestion","tool_input":tool_input}),
            )
        };
        let questions = json!([{"question":"Which?","header":"D1","options":[{"label":"a","description":"Option 1"},{"label":"b","description":"Option 2"}],"multiSelect":false}]);
        assert_eq!(call(json!({"questions": questions})).unwrap().0, "question");
        for answers in [json!({"Which?":"a"}), json!({}), Value::Null] {
            let (reason, next) =
                call(json!({"questions": questions, "answers": answers})).unwrap_err();
            assert!(reason.contains("cannot carry answers"), "{reason}");
            assert!(next.contains("without the answers field"), "{next}");
        }
    }

    #[test]
    fn doctor_accepts_the_ask_user_question_matcher_only_for_post_tool_use() {
        let command = format!("node {HOOK_FILE} post-tool-use");
        let narrow = |matcher: &str| {
            with_hook(
                "PostToolUse",
                json!({"matcher":matcher,"hooks":[{"type":"command","command":command}]}),
            )
        };
        assert!(
            doctor_for(&narrow("AskUserQuestion"))
                .unwrap()
                .starts_with("claude-code-hooks: ok")
        );
        assert!(
            doctor_for(&narrow("*"))
                .unwrap()
                .starts_with("claude-code-hooks: ok")
        );
        let line = doctor_for(&narrow("Bash")).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: PostToolUse: matcher"),
            "{line}"
        );
        let pre = with_hook(
            "PreToolUse",
            json!({"matcher":"AskUserQuestion","hooks":[{"type":"command","command":format!("node {HOOK_FILE} pre-tool-use")}]}),
        );
        let line = doctor_for(&pre).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: matcher"),
            "{line}"
        );
    }

    #[test]
    fn a_refused_stop_shows_the_core_refusal() {
        let (output, _) = run(
            "stop",
            json!({"session_id":"s-1"}),
            json!({"ok":false,"refusal":{"code":"state-io","message":"Cannot read the run.",
                "next":"Run adlc-next doctor.","audience":"agent"}}),
        );
        assert_eq!(output.code, 1);
        assert_eq!(
            output.stderr.as_deref(),
            Some("adlc-next: Cannot read the run. Run adlc-next doctor.")
        );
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
    fn a_subagent_stop_sent_to_the_stop_hook_is_a_notice_and_sends_nothing() {
        let (output, sent) = run(
            "stop",
            json!({"session_id":"s-1","agent_id":"a-1","hook_event_name":"SubagentStop"}),
            json!({"ok":true,"nudge":"Call done."}),
        );
        assert!(sent.is_empty());
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_none());
        let notice = output.stderr.unwrap();
        assert!(notice.contains("SubagentStop"), "{notice}");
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
                model: None,
                project: None,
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

    const HOOK_FILE: &str = "/synthetic/home/.claude/adlc-next/hook.mjs";

    fn synthetic_var(name: &str) -> Option<String> {
        (name == "HOME").then(|| "/synthetic/home".to_string())
    }

    fn doctor_for(settings: &str) -> Option<String> {
        let path = std::path::PathBuf::from("/synthetic/.claude/settings.json");
        // Doctor also checks that a node path in a hook command exists.
        doctor_line(&[(path, Some(settings.into()))], &synthetic_var, &|file| {
            file == Path::new(HOOK_FILE) || file == Path::new("/usr/bin/node")
        })
    }

    #[test]
    fn doctor_reports_a_hook_whose_node_is_not_on_path() {
        let settings = include_str!("../../../adapters/claude-code/settings.json");
        let path = std::path::PathBuf::from("/synthetic/.claude/settings.json");
        let var = |name: &str| match name {
            "HOME" => Some("/synthetic/home".to_string()),
            "PATH" => Some("/synthetic/bin".to_string()),
            _ => None,
        };
        let without = doctor_line(&[(path.clone(), Some(settings.into()))], &var, &|file| {
            file == Path::new(HOOK_FILE)
        })
        .unwrap();
        assert!(
            without.starts_with("claude-code-hooks: not active: ")
                && without.contains("no PATH folder holds node"),
            "{without}"
        );
        let node =
            Path::new("/synthetic/bin").join(if cfg!(windows) { "node.exe" } else { "node" });
        let with = doctor_line(&[(path, Some(settings.into()))], &var, &|file| {
            file == Path::new(HOOK_FILE) || file == node
        })
        .unwrap();
        assert!(with.starts_with("claude-code-hooks: ok ("), "{with}");
    }

    fn with_hook(claude_event: &str, group: Value) -> String {
        let mut settings: Value =
            serde_json::from_str(include_str!("../../../adapters/claude-code/settings.json"))
                .unwrap();
        settings["hooks"][claude_event] = json!([group]);
        settings.to_string()
    }

    #[test]
    fn a_cloud_session_needs_claude_code_and_the_remote_flag() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert!(cloud_session(&env(&[
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_REMOTE", "true")
        ])));
        assert!(cloud_session(&env(&[
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_REMOTE", "1")
        ])));
        for pairs in [
            &[("CLAUDECODE", "1")][..],
            &[("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "false")][..],
            &[("CLAUDECODE", "0"), ("CLAUDE_CODE_REMOTE", "true")][..],
            &[("CLAUDE_CODE_REMOTE", "true")][..],
        ] {
            let get = |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            };
            assert!(!cloud_session(&get), "{pairs:?}");
        }
    }

    #[test]
    fn the_claude_code_adapter_gives_no_chat_approval() {
        // The owner approves in a terminal or with approve --remote, so a cloud session
        // without grant keys has no route (contract §7.1).
        assert!(!chat_approval());
    }

    #[test]
    fn doctor_says_a_cloud_session_does_not_load_the_user_mcp_server() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        let user = Path::new("/home/a/.claude.json");
        let project = Path::new("/repo/.mcp.json");
        let entry = include_str!("../../../adapters/claude-code/mcp.json");
        let other = r#"{"mcpServers":{"mine":{"command":"mine"}}}"#;
        let local = env(&[("CLAUDECODE", "1")]);
        let cloud = env(&[("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "true")]);
        let outside = env(&[]);

        let line = mcp_line(&local, (user, Some(entry)), None).unwrap();
        assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");
        let line = mcp_line(&outside, (user, Some(entry)), None).unwrap();
        assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");

        // The case of the bug: the server is in the user's config file, which a cloud
        // session does not load, so the agent has no tool.
        let line = mcp_line(&cloud, (user, Some(entry)), Some((project, None))).unwrap();
        assert!(line.starts_with("claude-code-mcp: not loaded: this is a Claude Code cloud session, and it does not load MCP servers from /home/a/.claude.json."), "{line}");
        assert!(line.contains("`claude mcp list` reads that file"), "{line}");
        assert!(line.contains("Fix: a person runs adlc-next enable --only claude-code --project in the repository, which adds the adlc-next entry of adapters/claude-code/mcp.json under mcpServers in .mcp.json at the repository root, commits .mcp.json"), "{line}");

        // The repository's .mcp.json is loaded everywhere, so it counts first.
        for get in [&local as &dyn Fn(&str) -> Option<String>, &cloud, &outside] {
            let line = mcp_line(get, (user, None), Some((project, Some(entry)))).unwrap();
            assert_eq!(line, "claude-code-mcp: ok (/repo/.mcp.json)");
        }

        let line = mcp_line(&cloud, (user, Some(other)), Some((project, Some(other)))).unwrap();
        assert!(line.starts_with("claude-code-mcp: missing: no MCP server `adlc-next` in .mcp.json at the repository root, and a Claude Code cloud session loads no other"), "{line}");
        let line = mcp_line(&local, (user, None), Some((project, Some("not json")))).unwrap();
        assert!(
            line.starts_with(
                "claude-code-mcp: missing: no MCP server `adlc-next` in /home/a/.claude.json"
            ),
            "{line}"
        );
        assert!(line.contains("a person runs adlc-next enable"), "{line}");
        assert_eq!(mcp_line(&outside, (user, Some(other)), None), None);

        // Only a cloud session's own shell says so; a value other than true is not a cloud session.
        let not_cloud = env(&[("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "false")]);
        let line = mcp_line(&not_cloud, (user, Some(entry)), None).unwrap();
        assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");
        let setup_script = env(&[("CLAUDE_CODE_REMOTE", "true")]);
        let line = mcp_line(&setup_script, (user, Some(entry)), None).unwrap();
        assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");
    }

    #[test]
    fn doctor_names_missing_claude_code_hooks_only_when_adlc_next_is_configured() {
        let path = std::path::PathBuf::from("/synthetic/.claude/settings.json");
        let any = |_: &Path| true;
        let not_installed = |line: Option<String>| {
            let line = line.unwrap();
            assert!(
                line.starts_with("claude-code-hooks: not installed."),
                "{line}"
            );
            assert!(line.contains("a person runs adlc-next enable"), "{line}");
        };
        not_installed(doctor_line(&[(path.clone(), None)], &synthetic_var, &any));
        not_installed(doctor_for("{\"hooks\":{}}"));
        not_installed(doctor_line(&[], &synthetic_var, &any));
        let full = include_str!("../../../adapters/claude-code/settings.json");
        assert_eq!(
            doctor_for(full),
            Some("claude-code-hooks: ok (/synthetic/.claude/settings.json)".into())
        );
        let partial = json!({"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]}]}});
        let line = doctor_for(&partial.to_string()).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: missing: SessionStart, PostToolUse, Stop in "),
            "{line}"
        );
    }

    #[test]
    fn doctor_reports_disabled_hooks_at_any_level_as_not_active() {
        let user = std::path::PathBuf::from("/synthetic/home/.claude/settings.json");
        let local = std::path::PathBuf::from("/synthetic/repo/.claude/settings.local.json");
        let full = include_str!("../../../adapters/claude-code/settings.json");
        let files = [
            (user, Some(full.to_string())),
            (local, Some("{\"disableAllHooks\": true}".to_string())),
        ];
        let line = doctor_line(&files, &synthetic_var, &|_| true).unwrap();
        assert!(
            line.starts_with(
                "claude-code-hooks: not active: disableAllHooks is true in /synthetic/repo/.claude/settings.local.json"
            ),
            "{line}"
        );
        let off = json!({"disableAllHooks": false}).to_string();
        let files = [
            (files[0].0.clone(), files[0].1.clone()),
            (files[1].0.clone(), Some(off)),
        ];
        let line = doctor_line(&files, &synthetic_var, &|_| true).unwrap();
        assert!(line.starts_with("claude-code-hooks: ok ("), "{line}");
    }

    #[test]
    fn doctor_reports_a_narrow_matcher_as_not_active() {
        let command = "node \"$HOME/.claude/adlc-next/hook.mjs\" pre-tool-use";
        for matcher in [json!("Read"), json!("Bash|Write"), json!(1)] {
            let settings = with_hook(
                "PreToolUse",
                json!({"matcher": matcher, "hooks":[{"type":"command","command":command}]}),
            );
            let line = doctor_for(&settings).unwrap();
            assert!(
                line.starts_with("claude-code-hooks: not active: PreToolUse: matcher "),
                "{line}"
            );
        }
        for matcher in [json!("*"), json!("")] {
            let settings = with_hook(
                "PreToolUse",
                json!({"matcher": matcher, "hooks":[{"type":"command","command":command}]}),
            );
            assert!(
                doctor_for(&settings)
                    .unwrap()
                    .starts_with("claude-code-hooks: ok (")
            );
        }
        let settings = with_hook(
            "Stop",
            json!({"matcher":"never", "hooks":[{"type":"command","command":"adlc-next hook stop"}]}),
        );
        let line = doctor_for(&settings).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: Stop: matcher \"never\""),
            "{line}"
        );
    }

    #[test]
    fn doctor_reports_a_command_that_only_mentions_adlc_next_as_not_active() {
        for command in [
            "true # adlc-next hook pre-tool-use",
            "echo adlc-next hook pre-tool-use",
            "echo 'adlc-next hook pre-tool-use'",
            "adlc-next hook pre-tool-use || true",
            "adlc-next hook pre-tool-use; exit 0",
            "adlc-next hook stop",
            "adlc-next hook pre-tool-use extra",
            "node /synthetic/adlc-next/other.mjs pre-tool-use",
            "node \"$HOME/.claude/adlc-next/hook.mjs\" pre-tool-use $(true)",
            "node \"$UNSET_SYNTHETIC/adlc-next/hook.mjs\" pre-tool-use",
        ] {
            let settings = with_hook(
                "PreToolUse",
                json!({"matcher":"*","hooks":[{"type":"command","command":command}]}),
            );
            let line = doctor_for(&settings).unwrap();
            assert!(
                line.starts_with("claude-code-hooks: not active: PreToolUse: "),
                "{command}: {line}"
            );
        }
        let settings = with_hook(
            "PreToolUse",
            json!({"matcher":"*","hooks":[{"type":"prompt","command":"adlc-next hook pre-tool-use"}]}),
        );
        assert!(
            doctor_for(&settings)
                .unwrap()
                .starts_with("claude-code-hooks: not active: PreToolUse: ")
        );
        for command in [
            "adlc-next hook pre-tool-use",
            "'adlc-next' hook pre-tool-use",
            "node ~/.claude/adlc-next/hook.mjs pre-tool-use",
            "node ${HOME}/.claude/adlc-next/hook.mjs pre-tool-use",
            "/usr/bin/node '/synthetic/home/.claude/adlc-next/hook.mjs' pre-tool-use",
        ] {
            let settings = with_hook(
                "PreToolUse",
                json!({"matcher":"*","hooks":[{"type":"command","command":command}]}),
            );
            let line = doctor_for(&settings).unwrap();
            assert!(
                line.starts_with("claude-code-hooks: ok ("),
                "{command}: {line}"
            );
        }
    }

    #[test]
    fn doctor_reports_a_missing_hook_file_as_not_active() {
        let full = include_str!("../../../adapters/claude-code/settings.json");
        let path = std::path::PathBuf::from("/synthetic/.claude/settings.json");
        let line = doctor_line(&[(path, Some(full.into()))], &synthetic_var, &|_| false).unwrap();
        assert!(
            line.starts_with(
                "claude-code-hooks: not active: SessionStart: the hook file /synthetic/home/.claude/adlc-next/hook.mjs does not exist"
            ),
            "{line}"
        );
        assert!(line.contains("; PreToolUse: the hook file "), "{line}");
        assert!(line.contains("; Stop: the hook file "), "{line}");
        let relative = with_hook(
            "PreToolUse",
            json!({"matcher":"*","hooks":[{"type":"command","command":"node adlc-next/hook.mjs pre-tool-use"}]}),
        );
        let line = doctor_for(&relative).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: the hook file adlc-next/hook.mjs is not an absolute path"),
            "{line}"
        );
        let binary = with_hook(
            "PreToolUse",
            json!({"matcher":"*","hooks":[{"type":"command","command":"/synthetic/bin/adlc-next hook pre-tool-use"}]}),
        );
        let line = doctor_for(&binary).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: the binary /synthetic/bin/adlc-next does not exist"),
            "{line}"
        );
    }

    #[test]
    fn one_working_hook_is_enough_and_the_missing_events_are_named_with_broken_ones() {
        let settings = json!({"hooks":{
            "PreToolUse":[
                {"matcher":"Read","hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]},
                {"hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]}
            ],
            "Stop":[{"hooks":[{"type":"command","command":"echo adlc-next hook stop"}]}]
        }});
        let line = doctor_for(&settings.to_string()).unwrap();
        assert!(
            line.starts_with(
                "claude-code-hooks: not active: Stop: command `echo adlc-next hook stop` is not "
            ),
            "{line}"
        );
        assert!(
            line.contains(
                "; SessionStart: no hook runs adlc-next; PostToolUse: no hook runs adlc-next in "
            ),
            "{line}"
        );
        assert!(!line.contains("PreToolUse"), "{line}");
    }

    #[test]
    fn settings_files_include_the_managed_level() {
        let files = settings_files(
            |name| (name == "HOME").then(|| "/synthetic/home".to_string()),
            Some(Path::new("/synthetic/repo")),
        );
        assert_eq!(files.len(), 4);
        assert_eq!(files[3], managed_settings_file());
        assert!(files[3].ends_with("managed-settings.json"));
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
        // A command the guard cannot read says so, and does not blame the session flag.
        for command in [
            "adlc-next --session s-1:a-1 done --frozen-test-wrong \"tests/a.rs: total (12) is wrong\"",
            "adlc-next --session s-1:a-1 done 2>&1",
        ] {
            let (output, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert!(sent.is_empty(), "{command}");
            let out = stdout(&output);
            let reason = out["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap();
            assert!(
                reason.contains("could not read this adlc-next command"),
                "{command}: {out}"
            );
            assert!(!reason.contains("as its own session"), "{command}: {out}");
            assert!(
                reason.contains("Run `adlc-next --session 's-1:a-1' done …` alone"),
                "{command}: {out}"
            );
        }
        // The same report in single quotes reaches the guard as the child session.
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":"adlc-next --session s-1:a-1 done --frozen-test-wrong 'tests/a.rs: total (12) is wrong'"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "adlc_next");
        assert_eq!(sent[0]["session"], "s-1:a-1");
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
    fn a_search_that_names_the_program_word_names_no_verb() {
        for command in [
            "grep -rn 'premortem\\|build_steps' /src/adlc-next/crates | head",
            "grep -n 'fn done' /src/adlc-next/crates/adlc-core/src/engine.rs",
            "grep -rln status /home/user/adlc-next/docs | head -5 | wc -l",
            "egrep -n 'next|start' /src/adlc-next/README.md | cut -c1-80",
            "cd /src/adlc-next && grep -rn 'why' docs | tail -3",
            "ls /src/adlc-next/crates | grep status",
        ] {
            assert_eq!(names_agent_verb(command), None, "{command}");
        }
        for (command, verb) in [
            // A later stage that runs a program keeps the whole-line check.
            ("ls /usr/local/bin/adlc-next | xargs -I X X done", "done"),
            (
                "grep -l . /usr/local/bin/adlc-next | xargs -I X X done",
                "done",
            ),
            (
                "grep -l x /src/adlc-next/a | sort --compress-program=x done",
                "done",
            ),
            ("grep -rn done /src/adlc-next > /tmp/x; sh /tmp/x", "done"),
            ("grep -rn done /src/adlc-next & adlc-next status", "done"),
            ("grep -rn \"$X\" /src/adlc-next/docs done", "done"),
            ("grep -rn x /src/adlc-next # done", "done"),
            ("rg --pre adlc-next x done", "done"),
            ("grep x /src/adlc-next/a | adlc-next done", "done"),
            ("V=1 grep done /src/adlc-next/a", "done"),
            ("cat <<'E' | grep x\nadlc-next done\nE", "done"),
        ] {
            assert_eq!(names_agent_verb(command), Some(verb), "{command}");
        }
    }

    #[test]
    fn a_program_name_or_verb_that_the_shell_forms_names_a_verb() {
        for (command, verb) in [
            ("adlc\\-next start x", "start"),
            ("adlc-next st\\art x", "start"),
            ("a\\dlc-ne\\xt done", "done"),
            ("${x}-next start x", "start"),
            ("$x-next done", "done"),
            ("adlc-$y next", "next"),
            ("/usr/local/bin/adlc-$y status", "status"),
            ("adl?-next start x", "start"),
            ("adlc-nex[t] done", "done"),
            ("{adlc,x}-next next", "next"),
            ("adlc-next st$x", "start"),
            ("adlc-next $verb", "start"),
            ("${x}-next $verb", "start"),
            ("adlc-ne\\\nxt start x", "start"),
            ("sh -c 'adlc-ne\\\nxt st\\\nart x'", "start"),
        ] {
            assert_eq!(names_agent_verb(command), Some(verb), "{command}");
        }
        for command in [
            "echo $HOME && npm start",
            "ls docs/*.md && git status",
            "cat $f | head",
            "$EDITOR notes.md",
            "cp ${src}-old.txt start.txt",
            "echo '{}' > .mcp.json",
            "ls * && adlc-next mcp",
            "echo $? && npm start",
        ] {
            assert_eq!(names_agent_verb(command), None, "{command}");
        }
    }

    #[test]
    fn a_verb_word_counts_only_in_the_segment_of_the_program_word() {
        for command in [
            "cd /home/user/adlc-next && git status",
            "cd /home/user/adlc-next; grep -n done notes.md",
            "ls adlc-next || echo done",
            "pwd; cd ../adlc-next; git status",
            "stat /src/adlc-next/README.md\ngit status",
            "test -d adlc-next && git status 2>&1",
            "ls /src/adlc-next/docs; wc -l done.txt",
        ] {
            assert_eq!(names_agent_verb(command), None, "{command}");
        }
        for (command, verb) in [
            ("adlc-next done 2>&1", "done"),
            ("adlc-next 2>&1 done", "done"),
            ("adlc-next &>/dev/null status", "status"),
            ("git status && adlc-next done", "done"),
            ("echo done | xargs adlc-next", "done"),
            ("echo done |& xargs adlc-next", "done"),
            (
                "cd /x/adlc-next && cargo run --bin adlc-next -- next",
                "next",
            ),
            ("sh -c 'cd x; adlc-next answer D1 yes'", "answer"),
            ("x=adlc-next; $x done", "done"),
            ("cd /x/adlc-next && `echo done`", "done"),
            ("cd adlc-next && (done)", "done"),
            ("{ echo done; } | xargs adlc-next", "done"),
            ("f() { adlc-next \"$@\"; }; f status", "status"),
            ("cd adlc-next && \\\nstatus", "status"),
            ("printf done > /tmp/v; xargs -a /tmp/v adlc-next", "done"),
            ("echo done > /tmp/v\nxargs adlc-next < /tmp/v", "done"),
            ("cp /usr/local/bin/adlc-next /tmp/x && /tmp/x done", "done"),
            (
                "ln -s /usr/local/bin/adlc-next /tmp/x; /tmp/x status",
                "status",
            ),
            ("alias x=adlc-next\nx done", "done"),
            ("cat /usr/local/bin/adlc-next > /tmp/x; /tmp/x done", "done"),
            ("ls > adlc-next; sh adlc-next done", "done"),
            ("git -c alias.x=!adlc-next x && echo done", "done"),
            ("git -C /src/adlc-next status", "status"),
        ] {
            assert_eq!(names_agent_verb(command), Some(verb), "{command}");
        }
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
        // The core checks the shell folder of the verb, so the folder goes with it.
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","cwd":"/work/other","tool_name":"Bash","tool_input":{"command":"adlc-next done"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(
            sent[0]["args"],
            json!({"action":"done","workdir":"/work/other"})
        );
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done > x"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "bash");
    }

    #[test]
    fn the_mcp_tool_reaches_the_guard_as_the_agent_tool() {
        let tool = mcp_tool_name();
        assert_eq!(tool, "mcp__adlc-next__adlc_next");
        for verb in AGENT_VERBS {
            let (output, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-1","action":verb,"request":"Add a note"}}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert_eq!(output, HookOutput::silent(), "{verb}");
            assert_eq!(sent[0]["tool"], "adlc_next");
            assert_eq!(sent[0]["args"], json!({"action": verb}));
            assert_eq!(sent[0]["session"], "s-1");
            assert_eq!(sent[0]["parentSession"], Value::Null);
        }
        // A guard denial of the tool call is the hook's denial.
        let (output, _) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-1","action":"done"}}),
            json!({"ok":true,"decision":"deny","reason":"Synthetic reason.","next":"Synthetic next."}),
        );
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }

    #[test]
    fn a_subagent_mcp_call_must_name_its_own_child_session() {
        let tool = mcp_tool_name();
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":tool,"tool_input":{"session":"s-1:a-1","action":"done"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "adlc_next");
        assert_eq!(sent[0]["session"], "s-1:a-1");
        assert_eq!(sent[0]["parentSession"], "s-1");
        for input in [
            json!({"session":"s-1","action":"done"}),
            json!({"action":"done"}),
            json!({"session":"s-1:a-2","action":"done"}),
        ] {
            let (output, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","agent_id":"a-1","tool_name":tool,"tool_input":input}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert!(sent.is_empty(), "{input}");
            let out = stdout(&output);
            assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
            assert!(
                out["hookSpecificOutput"]["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .contains("session `s-1:a-1`"),
                "{out}"
            );
        }
        // The main session cannot call as another session either.
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-2","action":"next"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty());
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
    }

    #[test]
    fn owner_actions_and_other_mcp_inputs_are_denied_before_the_core() {
        let tool = mcp_tool_name();
        for (name, input) in [
            (
                tool.as_str(),
                json!({"session":"s-1","action":"approve","question":"P1","text":"yes"}),
            ),
            (tool.as_str(), json!({"session":"s-1","action":"confirm"})),
            (tool.as_str(), json!({"session":"s-1","action":"stop"})),
            (tool.as_str(), json!({"session":"s-1","action":"grant"})),
            (tool.as_str(), json!({"session":"s-1","action":"update"})),
            (tool.as_str(), json!({"session":"s-1"})),
            (
                tool.as_str(),
                json!({"session":"s-1","action":"next","reply":"yes"}),
            ),
            (
                tool.as_str(),
                json!({"session":"s-1","action":"start","grant":"g-1"}),
            ),
            (
                tool.as_str(),
                json!({"session":"s-1","action":"next","run":7}),
            ),
            (tool.as_str(), json!("next")),
            ("mcp__adlc-next__approve", json!({"session":"s-1"})),
        ] {
            let (output, sent) = run(
                "pre-tool-use",
                json!({"session_id":"s-1","tool_name":name,"tool_input":input}),
                json!({"ok":true,"decision":"allow"}),
            );
            assert!(sent.is_empty(), "{name} {input}");
            assert_eq!(
                stdout(&output)["hookSpecificOutput"]["permissionDecision"],
                "deny",
                "{name} {input}"
            );
        }
        // An MCP tool of another server stays an unmapped tool for the guard.
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":"mcp__other__adlc_next","tool_input":{"session":"s-1","action":"approve"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "mcp__other__adlc_next");
    }

    #[test]
    fn session_start_names_the_project_for_the_project_verbs() {
        let start = |project: Option<&Path>| {
            let mut file = Saved(String::new());
            hook_at_start(
                "session-start",
                &json!({"session_id":"s-9","hook_event_name":"SessionStart","source":"startup"})
                    .to_string(),
                &mut |_| panic!("session-start sends no request"),
                &mut |_, _| None,
                Some(&mut file as &mut dyn EnvFile),
                &mut || None,
                &mut || McpAtStart::Loaded,
                project,
            );
            file.0
        };
        let lines = start(Some(Path::new("/work/it's")));
        assert!(
            lines.contains("export ADLC_NEXT_PROJECT='/work/it'\\''s'\n"),
            "{lines}"
        );
        // Without a project the variable is not written, so the project verbs refuse.
        assert!(!start(None).contains(PROJECT_ENV));
    }

    #[test]
    fn only_the_verbs_that_change_state_need_the_project_repository() {
        assert_eq!(PROJECT_VERBS, ["start", "next", "done", "answer", "rebase"]);
        for verb in PROJECT_VERBS {
            assert!(AGENT_VERBS.contains(verb), "{verb}");
        }
        // Read-only and other verbs are not checked, even with no project at all.
        for verb in ["status", "why", "doctor", "dashboard", "report"] {
            assert!(
                project_repo_refusal(verb, Path::new("/no/such/folder"), None).is_none(),
                "{verb}"
            );
        }
        let refusal = project_repo_refusal("done", Path::new("/no/such/folder"), None).unwrap();
        assert_eq!(refusal.code, "project-repository");
        assert!(refusal.message.contains(PROJECT_ENV), "{}", refusal.message);
    }

    #[test]
    fn session_start_names_the_session_for_the_mcp_tool() {
        let output = hook(
            "session-start",
            &json!({"session_id":"s-9","hook_event_name":"SessionStart","source":"startup"})
                .to_string(),
            &mut |_| panic!("session-start sends no request"),
            None,
        );
        let context = stdout(&output)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            context.contains("adlc_next tool with `session` set to `s-9`"),
            "{context}"
        );
    }

    /// The session-start context for one answer of the MCP check, with the env file saved or not.
    fn start_context(mcp: McpAtStart, saved: bool) -> String {
        let mut file = Saved(String::new());
        let output = hook_at_start(
            "session-start",
            &json!({"session_id":"s-9","hook_event_name":"SessionStart","source":"startup"})
                .to_string(),
            &mut |_| panic!("session-start sends no request"),
            &mut |_, _| None,
            saved.then_some(&mut file as &mut dyn EnvFile),
            &mut || None,
            &mut || mcp.clone(),
            None,
        );
        stdout(&output)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn session_start_names_the_tool_only_when_claude_code_loaded_its_server() {
        assert_eq!(
            start_context(McpAtStart::Loaded, true),
            "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session. Call the adlc_next tool with `session` set to `s-9` and the action, for example action `next`. A subagent sets `session` to its own id, which a denial names. Without the tool, run the verbs in the shell as `adlc-next <verb>`, for example `adlc-next next`. Where a packet or reply says to call adlc_next with action X, use action X, or run the verb X. Relay owner questions and refusals word for word."
        );
        let missing = McpAtStart::Missing("synthetic reason".into());
        assert_eq!(
            start_context(missing.clone(), true),
            "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session. This session has no adlc_next tool, because synthetic reason. Do not search for the tool. Run the agent verbs in the shell as `adlc-next <verb>`, for example `adlc-next next`. Where a packet or reply says to call adlc_next with action X, run the verb X in the shell. Relay owner questions and refusals word for word."
        );
        let unsaved = start_context(missing, false);
        assert!(
            unsaved.contains(
                "in the shell as `adlc-next --session 's-9' <verb>`, with this session id."
            ),
            "{unsaved}"
        );
        assert!(!unsaved.contains("Call the adlc_next tool"), "{unsaved}");
    }

    #[test]
    fn the_mcp_server_loads_at_start_from_the_project_or_from_the_user_file_outside_the_cloud() {
        let user = Path::new("/synthetic/home/.claude.json");
        let entry = r#"{"mcpServers":{"adlc-next":{"command":"adlc-next","args":["mcp"]}}}"#;
        let other = r#"{"mcpServers":{"other":{"command":"other"}}}"#;
        for cloud in [false, true] {
            assert_eq!(
                mcp_at_start(cloud, Some((user, None)), Some(entry)),
                McpAtStart::Loaded
            );
            assert_eq!(mcp_at_start(cloud, None, Some(entry)), McpAtStart::Loaded);
        }
        assert_eq!(
            mcp_at_start(false, Some((user, Some(entry))), Some(other)),
            McpAtStart::Loaded
        );
        assert_eq!(
            mcp_at_start(true, Some((user, Some(entry))), Some(other)),
            McpAtStart::Missing(
                "this Claude Code cloud session does not load MCP servers from /synthetic/home/.claude.json when it starts".into()
            )
        );
        let none = McpAtStart::Missing(
            "no MCP server `adlc-next` is in .mcp.json at the repository root or in /synthetic/home/.claude.json".into(),
        );
        assert_eq!(mcp_at_start(false, Some((user, Some(other))), None), none);
        assert_eq!(
            mcp_at_start(true, Some((user, Some("not json"))), Some("{")),
            none
        );
        assert!(matches!(
            mcp_at_start(false, None, None),
            McpAtStart::Missing(why) if why.contains("the user's config file")
        ));
    }
}
