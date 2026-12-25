//! What the shell environment says about the Claude Code session, and doctor's
//! session and MCP lines.

use super::*;
use serde_json::{Value, json};
use std::path::Path;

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
        "triageDispatch": true,
        // The command line has no field to pass a start reply; `done` has --triage-reply.
        "triageStart": false,
        "judgeDispatch": true,
        // The packet asks owner questions through `AskUserQuestion`, and the
        // `post-tool-use` hook submits the person's answers (contract 8).
        "nativeQuestion": true,
        // Claude Code has no notification tool for the agent to call.
        "notifyTool": false,
    })
}

/// The capabilities that the `adlc_next` MCP tool reports at `start`. The tool carries
/// `triageReplies`, so the agent can run a `judge-dispatch` refusal's subagent and pass its
/// reply back (contract §5, "The triage subagent through the harness").
pub fn tool_capabilities() -> Value {
    let mut capabilities = capabilities();
    capabilities["triageDispatch"] = json!(true);
    capabilities["triageStart"] = json!(true);
    capabilities["judgeDispatch"] = json!(true);
    capabilities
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

/// The session model of `session`, from the transcript that its session-start record names
/// ([`super::transcript`]). `Err` says why the model is unknown. A subagent's child session
/// has no transcript of its own here, so its model is unknown. The value is a note only: it
/// never changes a gate decision.
pub fn recorded_session_model(common_dir: Option<&Path>, session: &str) -> Result<String, String> {
    super::transcript::model_in(&recorded_transcript(common_dir, session)?, session)
}

/// The chat size of `session` at `start`, from the same transcript. `None` when it is unknown.
pub fn recorded_context_tokens(common_dir: Option<&Path>, session: &str) -> Option<u64> {
    super::transcript::context_tokens_in(&recorded_transcript(common_dir, session).ok()?, session)
}

/// The texts that the person typed in the main chat of `session`, from the same transcript
/// ([`super::transcript::owner_texts_in`]). `Err` says why the core cannot read them.
pub fn recorded_owner_texts(common_dir: &Path, session: &str) -> Result<Vec<String>, String> {
    super::transcript::owner_texts_in(&recorded_transcript(Some(common_dir), session)?, session)
}

/// The bytes of the transcript that the session-start record of `session` names.
fn recorded_transcript(common_dir: Option<&Path>, session: &str) -> Result<Vec<u8>, String> {
    let common_dir = common_dir.ok_or_else(|| {
        "there is no Git repository here, so no session-start record names the transcript"
            .to_string()
    })?;
    let transcript = crate::launch_env::recorded_transcript(common_dir, session)?;
    super::transcript::read(&transcript, session)
}

/// Adds the facts of the session's transcript to an `adlc_next` tool request: the session
/// model to the `harness` report of `start` and `next`, and the chat size to `start`
/// (contract §8, "The chat size at `start`"). It reads the transcript once. Other requests
/// stay as they are.
pub fn add_transcript_facts(request: &mut Value, common_dir: Option<&Path>) {
    let wants_model =
        request["harness"].is_object() && request["harness"].get("sessionModel").is_none();
    let wants_size = request["op"] == "start" && request.get(crate::long_chat::FIELD).is_none();
    if !wants_model && !wants_size {
        return;
    }
    let session = request["session"].as_str().unwrap_or_default().to_string();
    let Ok(bytes) = recorded_transcript(common_dir, &session) else {
        return;
    };
    if wants_model && let Ok(model) = super::transcript::model_in(&bytes, &session) {
        request["harness"] = harness_report(Some(&model));
    }
    if wants_size && let Some(tokens) = super::transcript::context_tokens_in(&bytes, &session) {
        request[crate::long_chat::FIELD] = json!(tokens);
    }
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

/// Whether Claude Code started `session`: the session-start hook recorded it. A subagent's
/// child session `<session_id>:<agent_id>` shares the record of `<session_id>`.
pub fn started_by_claude_code(common_dir: &Path, session: &str) -> bool {
    let base = super::activity::stamped_session(session);
    matches!(
        crate::launch_env::read_record(common_dir, base),
        Ok(Some(_))
    )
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
pub const SESSION_START_FIX: &str = "a person runs adlc-next setup claude-code before the Claude Code session starts, then starts a new session; a running session does not load new hooks. In a cloud session, install adlc-next and run adlc-next setup claude-code in the environment's setup script. See adapters/claude-code/README.md, section Cloud sessions";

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

/// Doctor's `claude-code-model` line: the session model that `start` and `next` record, and
/// its source, or why it is unknown. `None` outside Claude Code or without a session id, where
/// the `claude-code-session` line already says what is missing.
pub fn model_line(
    get: &dyn Fn(&str) -> Option<String>,
    common_dir: Option<&Path>,
) -> Option<String> {
    if !inside_claude_code(get) {
        return None;
    }
    let text = |name: &str| get(name).filter(|value| !value.trim().is_empty());
    let session = text(SESSION_ENV).or_else(|| text(CLAUDE_SESSION_ENV))?;
    if let Some(model) = text(MODEL_ENV) {
        return Some(format!(
            "claude-code-model: ok (`{model}`, from {MODEL_ENV})"
        ));
    }
    Some(match recorded_session_model(common_dir, &session) {
        Ok(model) => format!("claude-code-model: ok (`{model}`, from the session transcript)"),
        Err(why) => format!(
            "claude-code-model: unknown: {why}. A run records the session model as unknown; this changes no gate decision"
        ),
    })
}

/// Claude Code sets this variable to `true` in the shell of a cloud session.
const CLAUDE_REMOTE_ENV: &str = "CLAUDE_CODE_REMOTE";

/// What a person does when a cloud session does not load the adapter's MCP server.
pub const CLOUD_MCP_FIX: &str = "a person runs adlc-next setup claude-code --project in the repository, which adds the adlc-next entry of adapters/claude-code/mcp.json under mcpServers in .mcp.json at the repository root, commits .mcp.json, and starts a new session; until then the agent runs the agent verbs in the shell. See adapters/claude-code/README.md, section Cloud sessions";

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
    /// A cloud session, and `.mcp.json` at the repository root does not name the server.
    /// The session can still give the tool, often as a deferred tool, so the agent tries to
    /// load it before it uses the shell. The text says why the core is not sure.
    Unsure(String),
    /// No such file names the server, outside a cloud session. The text says why.
    Missing(String),
}

/// The query of Claude Code's `ToolSearch` that loads the `adlc_next` tool when the session
/// holds it as a deferred tool.
pub fn mcp_tool_query() -> String {
    format!("select:{}", super::mcp_tool_name())
}

/// What the agent does in a cloud session when the core cannot see whether the session has
/// the `adlc_next` tool.
fn cloud_load_hint() -> String {
    format!(
        "A cloud session can still give the agent the {MCP_TOOL} tool, often as a deferred tool. To load it, the agent calls ToolSearch with query `{}`. When ToolSearch finds no such tool, the agent runs the agent verbs in the shell",
        mcp_tool_query()
    )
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
    match (in_user, cloud) {
        (true, false) => McpAtStart::Loaded,
        (true, true) => McpAtStart::Unsure(format!(
            "the `{MCP_SERVER}` server is only in {file}, and a cloud session does not always load that file when it starts"
        )),
        (false, true) => McpAtStart::Unsure(format!(
            "no MCP server `{MCP_SERVER}` is in .mcp.json at the repository root or in {file}"
        )),
        (false, false) => McpAtStart::Missing(format!(
            "no MCP server `{MCP_SERVER}` is in .mcp.json at the repository root or in {file}"
        )),
    }
}

/// Whether the Claude Code adapter gives the owner a way to approve in the chat.
pub fn chat_approval() -> bool {
    let capabilities = capabilities();
    ["approvalPage", "approvalPrompt"]
        .iter()
        .any(|name| capabilities[*name] == true)
}

/// Whether the Claude Code adapter reports the native question prompt, which can approve a
/// plan unless a file of the base sets `humanGates.promptApproval` to `off`.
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
/// session does not always load MCP servers from the user's config file, and can give the tool
/// as a deferred tool, so in a cloud session the line never says that the tool is absent.
/// `None` outside Claude Code when no file names the server.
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
            "claude-code-mcp: unsure: this is a Claude Code cloud session, and the `{MCP_SERVER}` server is only in {}, which a cloud session does not always load when it starts. {}. To load the server in every cloud session: {CLOUD_MCP_FIX}",
            user.0.display(),
            cloud_load_hint()
        ),
        (false, true) => format!(
            "claude-code-mcp: missing: no MCP server `{MCP_SERVER}` in .mcp.json at the repository root or in {}. {}. Fix: {CLOUD_MCP_FIX}",
            user.0.display(),
            cloud_load_hint()
        ),
        (false, false) if inside => format!(
            "claude-code-mcp: missing: no MCP server `{MCP_SERVER}` in {}, so the agent gets no {MCP_TOOL} tool and runs the agent verbs in the shell. Fix: a person runs adlc-next setup claude-code, then starts a new Claude Code session",
            user.0.display()
        ),
        (false, false) => return None,
    })
}
