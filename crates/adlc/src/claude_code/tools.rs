//! How the guard reads Claude Code tool calls: the tool name mapping, the agent verbs in
//! a shell command, and the `adlc_next` MCP tool.

use adlc_paths::shell::{AgentCommand, agent_command};
use serde_json::Value;

/// Whether a `Monitor` input is its shell form: a `command` string and no other source.
/// That form runs the command in the same shell as `Bash`, so the guard reads it as `Bash`.
/// Any other form keeps the name `Monitor`; the guard reads the WebSocket form as a read and
/// every other form as a call it cannot read.
pub(super) fn monitor_command(tool: &str, input: &Value) -> bool {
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

/// The name of the MCP server that `adlc-next setup` adds to Claude Code.
pub const MCP_SERVER: &str = "adlc-next";
/// The one tool of the MCP server.
pub const MCP_TOOL: &str = "adlc_next";
/// The text fields of the `adlc_next` MCP tool. [`MCP_JUDGE_REPLIES`] is the one other field.
pub const MCP_FIELDS: &[&str] = &[
    "session",
    "action",
    "run",
    "request",
    "arguments",
    "step",
    "question",
    "text",
    "reply",
    "reason",
    "items",
    "proxy",
    "proxyNote",
    "artifacts",
    "diagram",
    "context",
    "handoff",
    "longChat",
];

/// The denial of `artifacts`, `diagram` or `context` on an action other than `start`: only
/// `start` sets a run's artifacts and plan diagram levels and takes the agent's context of the
/// chat. `None` when the call may carry it.
pub fn mcp_artifacts_denial(
    verb: &str,
    object: &serde_json::Map<String, Value>,
) -> Option<(String, String)> {
    ["artifacts", "diagram", "context", "handoff", "longChat"]
        .into_iter()
        .find(|field| object.contains_key(*field) && verb != "start")
        .map(|field| {
            let what = if field == "context" {
                "takes the context of the chat".to_string()
            } else if matches!(field, "handoff" | "longChat") {
                format!("takes `{field}`")
            } else {
                format!("sets a run's {field} level")
            };
            (
                format!(
                    "The adlc_next action `{verb}` has no field `{field}`. Only `start` {what}."
                ),
                format!("Call adlc_next with action `{verb}` without `{field}`."),
            )
        })
}

/// The field of the `adlc_next` MCP tool that carries the triage subagents' replies,
/// an object of packet ids to reply text (contract §5, "The triage subagent through the
/// harness").
pub const MCP_TRIAGE_REPLIES: &str = "triageReplies";
/// The old name of [`MCP_TRIAGE_REPLIES`]; ADLC still reads it.
pub const MCP_JUDGE_REPLIES: &str = "judgeReplies";

/// The other field of the `adlc_next` MCP tool that is not text: the owner's answers to
/// several planner questions, a list of `{question, text, reply}` entries (contract §7.2,
/// "Several answers in one call"). Only `answer` takes it.
pub const MCP_ANSWERS: &str = "answers";

/// The third field of the `adlc_next` MCP tool that is not text: the settings that the owner
/// asks for in their own words, a list of `{key, value, quote}` entries (contract §12,
/// "Settings for one run"). Only `start` and `next` take it.
pub const MCP_OVERRIDES: &str = "overrides";

/// The object field of the `adlc_next` MCP tool that holds a leader answer's params: the
/// `leaderCall` params of an ask block's option (contract §12, "Leader answers").
pub const MCP_PARAMS: &str = "params";

/// The action of the `adlc_next` MCP tool that sends a leader answer: an opted-in leader chat
/// answers an unsigned wait of a child run in the owner's place (contract §12, "Leader
/// answers"). ADLC checks the base limit, the owner's opt-in and the leader link.
pub const MCP_LEADER_ANSWER: &str = crate::leader_answer::OP;

/// The action of the `adlc_next` MCP tool that asks the owner to let this leader chat answer
/// for a child run. ADLC returns a native question prompt; only the owner's choice in it,
/// which the `PostToolUse` hook reads, turns leader answers on (contract §12, "Leader answers").
pub const MCP_LEADER_OPT_IN: &str = crate::leader_answer::OPT_IN_OP;

/// The only fields of an [`MCP_LEADER_ANSWER`] call.
pub const MCP_LEADER_FIELDS: &[&str] = &["session", "action", "run", "reason", MCP_PARAMS];

/// The denial of [`MCP_PARAMS`] on an action other than [`MCP_LEADER_ANSWER`], or of a leader
/// answer with another field, without params or without a reason. `None` when the call's
/// fields are right.
pub fn mcp_leader_answer_denial(
    verb: &str,
    object: &serde_json::Map<String, Value>,
) -> Option<(String, String)> {
    let next = format!(
        "Call adlc_next with action `{MCP_LEADER_ANSWER}`, the run, your own one-line reason, and the selected option's leaderCall params as `{MCP_PARAMS}`."
    );
    if verb != MCP_LEADER_ANSWER {
        return object.contains_key(MCP_PARAMS).then(|| {
            (
                format!(
                    "The adlc_next action `{verb}` has no field `{MCP_PARAMS}`. Only `{MCP_LEADER_ANSWER}` takes it."
                ),
                format!("Call adlc_next with action `{verb}` without `{MCP_PARAMS}`."),
            )
        });
    }
    if let Some(key) = object
        .keys()
        .find(|key| !MCP_LEADER_FIELDS.contains(&key.as_str()))
    {
        return Some((
            format!(
                "The adlc_next action `{MCP_LEADER_ANSWER}` has no field `{key}`. It takes only session, run, reason and {MCP_PARAMS}: never the owner's words or a proxy."
            ),
            next,
        ));
    }
    let missing = if !object.get(MCP_PARAMS).is_some_and(Value::is_object) {
        Some(MCP_PARAMS)
    } else if object
        .get("reason")
        .and_then(Value::as_str)
        .is_none_or(|reason| reason.trim().is_empty())
    {
        Some("reason")
    } else {
        None
    }?;
    Some((
        format!("The adlc_next action `{MCP_LEADER_ANSWER}` needs `{missing}`."),
        next,
    ))
}

/// Every field name of the `adlc_next` MCP tool, for a denial that lists them.
pub fn mcp_field_list() -> String {
    MCP_FIELDS
        .iter()
        .chain([
            &MCP_TRIAGE_REPLIES,
            &MCP_JUDGE_REPLIES,
            &MCP_ANSWERS,
            &MCP_OVERRIDES,
            &MCP_PARAMS,
        ])
        .copied()
        .collect::<Vec<_>>()
        .join(", ")
}

/// The denial of [`MCP_ANSWERS`] on an action other than `answer`, or with a value that is not
/// a list of objects of text. ADLC checks each entry's fields. `None` when the call has no
/// such field, or a valid one.
pub fn mcp_answers_denial(
    verb: &str,
    object: &serde_json::Map<String, Value>,
) -> Option<(String, String)> {
    let value = object.get(MCP_ANSWERS)?;
    if verb != MCP_REPLY_ACTION {
        return Some((
            format!(
                "The adlc_next action `{verb}` has no field `{MCP_ANSWERS}`. Only `{MCP_REPLY_ACTION}` takes it."
            ),
            format!("Call adlc_next with action `{verb}` without `{MCP_ANSWERS}`."),
        ));
    }
    let valid = value.as_array().is_some_and(|entries| {
        entries.iter().all(|entry| {
            entry
                .as_object()
                .is_some_and(|fields| fields.values().all(Value::is_string))
        })
    });
    (!valid).then(|| {
        (
            format!("The adlc_next field `{MCP_ANSWERS}` is not a list of objects of text."),
            format!(
                "Pass `{MCP_ANSWERS}` as a list with one {{question, text, reply}} entry for each answered question."
            ),
        )
    })
}

/// Whether the action takes [`MCP_JUDGE_REPLIES`]: only `start` and `done` ask the judge.
pub fn takes_judge_replies(verb: &str) -> bool {
    matches!(verb, "start" | "done")
}

/// The denial of [`MCP_JUDGE_REPLIES`] on an action that does not take it, or with a value
/// that is not an object of text. `None` when the call has no such field, or a valid one.
pub fn mcp_judge_replies_denial(
    verb: &str,
    object: &serde_json::Map<String, Value>,
) -> Option<(String, String)> {
    for field in [MCP_TRIAGE_REPLIES, MCP_JUDGE_REPLIES] {
        let Some(value) = object.get(field) else {
            continue;
        };
        if !takes_judge_replies(verb) {
            return Some((
                format!(
                    "The adlc_next action `{verb}` has no field `{field}`. Only `start` and `done` take the triage subagent's replies."
                ),
                format!("Call adlc_next with action `{verb}` without `{field}`."),
            ));
        }
        let valid = value
            .as_object()
            .is_some_and(|replies| replies.values().all(Value::is_string));
        if !valid {
            return Some((
                format!("The adlc_next field `{field}` is not an object of text."),
                format!(
                    "Pass `{field}` as an object that maps each triage packet id to the subagent's reply text."
                ),
            ));
        }
    }
    None
}

/// The action of the `adlc_next` MCP tool that asks ADLC where a new request runs, as the
/// adapter's `command` operation does (contract §8, "The `adlc_next` MCP tool"). It takes the
/// owner's request in `arguments`.
pub const MCP_COMMAND: &str = "command";

/// The denial of `arguments` on an action other than [`MCP_COMMAND`]: only `command` takes
/// the owner's request in `arguments`. `None` when the call may carry it.
pub fn mcp_arguments_denial(
    verb: &str,
    object: &serde_json::Map<String, Value>,
) -> Option<(String, String)> {
    (verb != MCP_COMMAND && object.contains_key("arguments")).then(|| {
        (
            format!(
                "The adlc_next action `{verb}` has no field `arguments`. Only `{MCP_COMMAND}` takes the owner's request in `arguments`."
            ),
            format!("Call adlc_next with action `{verb}` without `arguments`."),
        )
    })
}

/// The action of the `adlc_next` MCP tool that takes `reply` for a planner question: the
/// owner's own words, as `answer --reply` takes them on the command line.
pub const MCP_REPLY_ACTION: &str = "answer";

/// The action of the `adlc_next` MCP tool that relays the owner's chat approval of a plan.
/// ADLC signs it only where the run's trusted base sets `humanGates.chatApproval` to
/// `allowed` (contract §8, "Plan approval in the chat under Claude Code").
pub const MCP_APPROVE: &str = "approve";

/// The action of the `adlc_next` MCP tool that relays the owner's chat message to stop the
/// run. ADLC stops the run only where the trusted base allows a relayed chat approval,
/// and only for a question that is open in the run (contract §8, "Stop in the chat under
/// Claude Code"). It is not the person's `stop` verb, which stays out of the tool.
pub const MCP_CHAT_STOP: &str = "chat-stop";

/// The only fields of an [`MCP_APPROVE`] or [`MCP_CHAT_STOP`] call. Only [`MCP_APPROVE`]
/// takes `items`: the feedback items of a relayed reopen.
pub const MCP_APPROVE_FIELDS: &[&str] = &["session", "action", "run", "question", "reply", "items"];

/// Whether the action relays the owner's own chat words: [`MCP_APPROVE`] or
/// [`MCP_CHAT_STOP`].
pub fn owner_relay(verb: &str) -> bool {
    verb == MCP_APPROVE || verb == MCP_CHAT_STOP
}

/// Whether the action takes the owner's words in `reply`.
pub fn takes_reply(verb: &str) -> bool {
    verb == MCP_REPLY_ACTION || owner_relay(verb)
}

/// The denial of `reply` on an action that does not take it.
pub fn mcp_reply_denial(verb: &str) -> (String, String) {
    (
        format!(
            "The adlc_next action `{verb}` has no field `reply`. Only `{MCP_REPLY_ACTION}`, `{MCP_APPROVE}` and `{MCP_CHAT_STOP}` take the owner's words in `reply`."
        ),
        format!("Call adlc_next with action `{verb}` without `reply`."),
    )
}

/// The denial of an owner relay call ([`owner_relay`]) with a field that it does not take,
/// or without a nonempty `question` and `reply`. `None` when the call's fields are right.
pub fn mcp_approve_denial(object: &serde_json::Map<String, Value>) -> Option<(String, String)> {
    let verb = object
        .get("action")
        .and_then(Value::as_str)
        .filter(|verb| owner_relay(verb))
        .unwrap_or(MCP_APPROVE);
    if let Some(key) = object.keys().find(|key| {
        !MCP_APPROVE_FIELDS.contains(&key.as_str()) || (verb != MCP_APPROVE && *key == "items")
    }) {
        return Some(mcp_approve_field_denial(verb, key));
    }
    let missing = ["question", "reply"].into_iter().find(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .is_none_or(|text| text.trim().is_empty())
    })?;
    Some((
        format!("The adlc_next action `{verb}` needs a nonempty `{missing}`."),
        relay_next(verb),
    ))
}

fn relay_next(verb: &str) -> String {
    if verb == MCP_CHAT_STOP {
        format!(
            "Call adlc_next with action `{MCP_CHAT_STOP}`, the id of a question that is open in the run as question and the owner's words verbatim as reply."
        )
    } else {
        format!(
            "Call adlc_next with action `{MCP_APPROVE}`, the open approval question id as question and the owner's words verbatim as reply."
        )
    }
}

fn mcp_approve_field_denial(verb: &str, key: &str) -> (String, String) {
    (
        format!(
            "The adlc_next tool has no action `{verb}` with the field `{key}`. `{verb}` takes only session, run, question{} and reply.",
            if verb == MCP_APPROVE { ", items" } else { "" }
        ),
        relay_next(verb),
    )
}

/// The actions of the `adlc_next` MCP tool: the agent verbs, [`MCP_COMMAND`], [`MCP_APPROVE`],
/// [`MCP_CHAT_STOP`], [`MCP_LEADER_ANSWER`] and [`MCP_LEADER_OPT_IN`].
pub fn mcp_actions() -> Vec<&'static str> {
    AGENT_VERBS
        .iter()
        .copied()
        .chain([
            MCP_COMMAND,
            MCP_APPROVE,
            MCP_CHAT_STOP,
            MCP_LEADER_ANSWER,
            MCP_LEADER_OPT_IN,
        ])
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
    let fields = mcp_field_list();
    let Some(object) = input.as_object() else {
        return Err((
            "The adlc_next tool input is not a JSON object.".into(),
            format!("Call adlc_next with the fields {fields}."),
        ));
    };
    if let Some(key) = object.keys().find(|key| {
        !MCP_FIELDS.contains(&key.as_str())
            && *key != MCP_TRIAGE_REPLIES
            && *key != MCP_JUDGE_REPLIES
            && *key != MCP_ANSWERS
            && *key != MCP_OVERRIDES
            && *key != MCP_PARAMS
    }) {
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
                "The adlc_next tool has no action `{action}`. Owner actions, such as confirm, stop, grant and update, are reserved for the person."
            ),
            format!(
                "Use one of the actions {}. For an owner decision, relay the owner's chat words with approve or chat-stop. Otherwise the owner decides on ADLC's page from an OpenCode chat, or in their terminal.",
                mcp_actions().join(", ")
            ),
        ));
    };
    if object.contains_key("reply") && !takes_reply(verb) {
        return Err(mcp_reply_denial(verb));
    }
    if let Some(denial) = mcp_judge_replies_denial(verb, object) {
        return Err(denial);
    }
    if let Some(denial) = mcp_answers_denial(verb, object) {
        return Err(denial);
    }
    if let Some(denial) = mcp_leader_answer_denial(verb, object) {
        return Err(denial);
    }
    if let Some(denial) = mcp_artifacts_denial(verb, object) {
        return Err(denial);
    }
    if let Some(denial) = mcp_arguments_denial(verb, object) {
        return Err(denial);
    }
    if owner_relay(verb)
        && let Some(denial) = mcp_approve_denial(object)
    {
        return Err(denial);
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
    agent_verb_reading(command).map(|(verb, _)| verb)
}

/// The agent verb of [`names_agent_verb`], and whether the refusal may name it as a verb of
/// the line. `false` means that no word of the line is the verb, only an expansion
/// elsewhere in the line could form it ([`expanded_agent_verb`]), and no command with a
/// literal program word has an expansion ([`program_command_expands`]). The guard then
/// does not know the verb, so a refusal must not name one.
pub(crate) fn agent_verb_reading(command: &str) -> Option<(&'static str, bool)> {
    if let Some(AgentCommand { verb, .. }) = agent_command(command) {
        return Some((verb, true));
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
        .map(|verb| (verb, true))
        .or_else(|| {
            // An expansion elsewhere in the line forms no program word. When every command
            // that holds the program word only names or searches a folder, such as the
            // `cd` into the checkout of a project with this name, the line runs no verb.
            expanded_agent_verb(command)
                .filter(|&(_, named)| named || !program_commands_inert(command))
        })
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
///
/// The flag is `false` when no word of the line is the verb, the program word is literal,
/// and no command with the program word has an expansion. See [`agent_verb_reading`].
fn expanded_agent_verb(command: &str) -> Option<(&'static str, bool)> {
    let parts: Vec<String> = adlc_paths::shell::code_parts(&leading_assignment_output(command))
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
        (_, true, Some(verb), _) => Some((verb, true)),
        (_, true, None, Some(verb)) => Some((verb, true)),
        (true, false, None, Some(verb)) => Some((verb, program_command_expands(command))),
        _ => None,
    }
}

/// `command` without the `$` of a command substitution that starts the value of an
/// assignment at the start of the line, such as `s=$(date +%s); adlc-next doctor`. The shell
/// puts that output in the variable and does not split it into words, so it forms no program
/// name or verb. The line then reads as `s=X; …`. The words inside the substitution still
/// count, and so does any later `$`, such as `$s`. Only the first word of the line is read
/// this way: no quote or backslash can come before it, so it is always an assignment.
fn leading_assignment_output(command: &str) -> String {
    let joined = command.replace("\\\n", "");
    let rest = joined.trim_start_matches([' ', '\t', '\n']);
    let start = joined.len() - rest.len();
    let name = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let named = name > 0 && !rest.starts_with(|c: char| c.is_ascii_digit());
    if named && rest[name..].starts_with("=$(") {
        let dollar = start + name + 1;
        return format!("{}{}", &joined[..dollar], &joined[dollar + 1..]);
    }
    joined
}

/// Whether a command of `command` that has a literal program word also has a `$`, so an
/// expansion may form the verb of that call. The line splits into commands at `;`, `&`,
/// `|` and line breaks outside quotes and after no backslash. The split reads less than
/// the shell does: a `$` anywhere in such a command counts, also inside quotes. So a
/// `false` only says that the expansions of the line are outside each command that names
/// the program.
fn program_command_expands(command: &str) -> bool {
    program_commands(command)
        .iter()
        .any(|text| text.contains('$'))
}

/// Whether every command of `command` that has a literal program word is plain text that
/// only names or searches a folder or file ([`inert_pipeline`]). A command with an
/// expansion, a redirect, or a program that may run the word is not inert.
fn program_commands_inert(command: &str) -> bool {
    let commands = program_commands(command);
    !commands.is_empty()
        && commands.iter().all(|text| {
            adlc_paths::shell::plain_pipelines(text)
                .is_some_and(|pipelines| pipelines.iter().all(|pipeline| inert_pipeline(pipeline)))
        })
}

/// The commands of `command` that have a literal program word, split as
/// [`program_command_expands`] describes.
fn program_commands(command: &str) -> Vec<String> {
    let joined = command.replace("\\\n", "");
    let mut commands = vec![String::new()];
    let (mut single, mut double, mut escaped) = (false, false, false);
    for c in joined.chars() {
        let split = !escaped && !single && !double && matches!(c, ';' | '&' | '|' | '\n');
        match c {
            _ if escaped => escaped = false,
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            _ => {}
        }
        if split {
            commands.push(String::new());
        } else {
            commands.last_mut().expect("one command").push(c);
        }
    }
    commands
        .into_iter()
        .filter(|text| {
            let words: String = text
                .chars()
                .filter(|c| !matches!(c, '\'' | '"' | '+' | '\\'))
                .collect::<String>()
                .to_ascii_lowercase();
            program_words(&words)
        })
        .collect()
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
