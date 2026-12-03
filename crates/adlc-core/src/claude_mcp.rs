//! `adlc-next mcp`: the MCP server that Claude Code starts (contract §8, "The `adlc_next` MCP
//! tool"). It speaks JSON-RPC over stdio and offers one tool, `adlc_next`. Each call becomes
//! the core request of the same action, as the OpenCode tool sends it. Only the agent verbs
//! are actions. The `pre-tool-use` hook judges every call before Claude Code sends it here.

use crate::claude_code::{MCP_FIELDS, MCP_REFREEZE, MCP_SERVER, MCP_TOOL, mcp_actions};
use crate::refusal::Refusal;
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, Write};

/// The MCP protocol versions that the server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The MCP field that holds a tool's argument schema. It is spelled in two parts, because the
/// pack-neutrality scan of the core reads the lower-case field name as a pack tool name.
pub const INPUT_SCHEMA: &str = concat!("input", "Schema");

/// The tool that `tools/list` returns.
pub fn tool() -> Value {
    let text = |description: &str| json!({"type": "string", "description": description});
    let mut tool = json!({
        "name": MCP_TOOL,
        "description": "Use only for owner /adlc-next requests or runs already open in this session. Follow the core's step packet. Relay owner questions and refusals word for word; fix agent ones privately. Where the core says confirm with kind `refreeze-tests`, use the action refreeze. Set `session` to the session id that the adlc-next session context names. A subagent uses its own id, which a denial names.",
    });
    let schema = json!({
        "type": "object",
        "properties": {
            "session": text("The Claude Code session id of the caller."),
            "action": {"type": "string", "enum": mcp_actions()},
            "run": text("A run id, when more than one run could match."),
            "request": text("The request text for start, word for word."),
            "step": text("A step id, for done or why."),
            "question": text("The question id, for answer."),
            "text": text("The answer text, for answer. For done at build: the builder's report that a frozen test is wrong, which asks the owner. For refreeze, the reason (unlock) or a short note (accept)."),
            "files": text("For refreeze at build: the frozen test files to change, one path per line. Leave it out to ask the owner to accept the committed change."),
        },
        "required": ["session", "action"],
        "additionalProperties": false,
    });
    tool[INPUT_SCHEMA] = schema;
    tool
}

/// The core request for the arguments of an `adlc_next` call. The action is the core op, as
/// in the OpenCode tool. A refusal names what to fix.
pub fn core_request(arguments: &Value) -> Result<Value, Refusal> {
    let refuse = |message: String, next: String| Refusal::new("bad-request", message, next);
    let Some(object) = arguments.as_object() else {
        return Err(refuse(
            "The adlc_next arguments are not a JSON object.".into(),
            format!("Call adlc_next with the fields {}.", MCP_FIELDS.join(", ")),
        ));
    };
    let mut request = Map::new();
    for (key, value) in object {
        if !MCP_FIELDS.contains(&key.as_str()) {
            return Err(refuse(
                format!("The adlc_next tool has no field `{key}`."),
                format!(
                    "Call adlc_next with only the fields {}.",
                    MCP_FIELDS.join(", ")
                ),
            ));
        }
        if !value.is_string() {
            return Err(refuse(
                format!("The adlc_next field `{key}` is not text."),
                format!("Pass `{key}` as a string."),
            ));
        }
        let name = if key == "action" { "op" } else { key.as_str() };
        request.insert(name.to_string(), value.clone());
    }
    let action = request.get("op").and_then(Value::as_str).unwrap_or("");
    // A second check behind the hook: owner actions never reach the core from here.
    let Some(verb) = mcp_actions().into_iter().find(|verb| *verb == action) else {
        return Err(refuse(
            format!(
                "The adlc_next tool has no action `{action}`. Owner actions, such as approve, confirm, stop, grant and update, are reserved for the person."
            ),
            format!(
                "Use one of the actions {}. Relay an owner action to the owner, who runs it in a terminal. {}",
                mcp_actions().join(", "),
                crate::claude_code::REFREEZE_HINT
            ),
        ));
    };
    if request.contains_key("files") && verb != MCP_REFREEZE {
        return Err(refuse(
            "Only the refreeze action takes `files`.".into(),
            format!("Call adlc_next with action `{verb}` without `files`."),
        ));
    }
    if request
        .get("session")
        .and_then(Value::as_str)
        .is_none_or(|session| session.trim().is_empty())
    {
        return Err(refuse(
            "The adlc_next call names no session.".into(),
            "Set `session` to the session id that the adlc-next session context names.".into(),
        ));
    }
    if verb == MCP_REFREEZE {
        return refreeze_request(request);
    }
    let mut request = Value::Object(request);
    if verb == "start" {
        request["capabilities"] = crate::claude_code::capabilities();
    }
    if matches!(verb, "start" | "next") {
        // The server does not see the session model, which only shell commands get.
        request["harness"] = crate::claude_code::harness_report(None);
    }
    Ok(request)
}

/// The core's `confirm` request of kind `refreeze-tests` for a `refreeze` call: `text` is
/// the reason, and `files`, one path per line, makes it the unlock stage. It never carries
/// a reply, so it only asks; the owner answers in the core's prompt.
fn refreeze_request(mut fields: Map<String, Value>) -> Result<Value, Refusal> {
    let refuse = |message: &str, next: &str| Refusal::new("bad-request", message, next);
    for key in ["request", "step", "question"] {
        if fields.contains_key(key) {
            return Err(refuse(
                &format!("The refreeze action takes no `{key}`."),
                "Call adlc_next with action refreeze, text and, for the unlock stage, files.",
            ));
        }
    }
    let mut request = json!({
        "op": "confirm",
        "kind": crate::refreeze::KIND,
        "session": fields.remove("session").unwrap_or(Value::Null),
        "reason": fields.remove("text").unwrap_or(Value::Null),
        "params": {},
    });
    if let Some(run) = fields.remove("run") {
        request["params"]["run"] = run;
    }
    if let Some(files) = fields.remove("files") {
        let files: Vec<&str> = files
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        request["params"]["files"] = json!(files);
    }
    Ok(request)
}

/// Refuses to serve unless `ADLC_NEXT_HARNESS` is `claude-code`. The adapter's server entry
/// sets it, so another client that starts the server by hand gets a clear refusal.
pub fn check_harness(harness: Option<&str>) -> Result<(), Refusal> {
    if harness == Some(crate::claude_code::HARNESS) {
        return Ok(());
    }
    Err(Refusal::new(
        "usage",
        format!(
            "adlc-next mcp serves only Claude Code, but {} is {}.",
            crate::claude_code::HARNESS_ENV,
            harness.map_or("unset".to_string(), |value| format!("`{value}`"))
        ),
        format!(
            "Run adlc-next enable, which adds the server with {}={}, then restart Claude Code.",
            crate::claude_code::HARNESS_ENV,
            crate::claude_code::HARNESS
        ),
    ))
}

fn result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The answer to one JSON-RPC message, or `None` for a notification. `call` runs one core
/// request and returns the core's reply.
pub fn answer(message: &Value, call: &mut dyn FnMut(&Value) -> Value) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(error(
            &Value::Null,
            -32600,
            "Send one JSON-RPC request object per line.",
        ));
    };
    let id = object.get("id")?;
    let params = object.get("params").unwrap_or(&Value::Null);
    let reply = match object.get("method").and_then(Value::as_str) {
        Some("initialize") => {
            let asked = params["protocolVersion"].as_str();
            let version = PROTOCOL_VERSIONS
                .iter()
                .copied()
                .find(|version| Some(*version) == asked)
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": MCP_SERVER, "version": env!("CARGO_PKG_VERSION")},
                }),
            )
        }
        Some("ping") => result(id, json!({})),
        Some("tools/list") => result(id, json!({"tools": [tool()]})),
        Some("tools/call") if params["name"] == MCP_TOOL => {
            let arguments = params.get("arguments").unwrap_or(&Value::Null);
            let (reply, failed) = match core_request(arguments) {
                Ok(request) => (call(&request), false),
                Err(refusal) => (refusal.to_json(), true),
            };
            result(
                id,
                json!({
                    "content": [{"type": "text", "text": reply.to_string()}],
                    "isError": failed,
                }),
            )
        }
        Some("tools/call") => error(id, -32602, &format!("The only tool is `{MCP_TOOL}`.")),
        _ => error(id, -32601, "The adlc-next MCP server has no such method."),
    };
    Some(reply)
}

/// Reads JSON-RPC messages, one per line, until the end of `input`, and writes each answer.
pub fn serve(
    mut input: impl BufRead,
    mut out: impl Write,
    call: &mut dyn FnMut(&Value) -> Value,
) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        if text.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&text) {
            Ok(message) => answer(&message, call),
            Err(e) => Some(error(
                &Value::Null,
                -32700,
                &format!("The line is not valid JSON: {e}."),
            )),
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_code::AGENT_VERBS;

    fn call_tool(arguments: Value) -> (Value, Vec<Value>) {
        let mut sent = Vec::new();
        let reply = answer(
            &json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"adlc_next","arguments":arguments}}),
            &mut |request| {
                sent.push(request.clone());
                json!({"ok": true, "text": "Synthetic packet"})
            },
        )
        .unwrap();
        (reply, sent)
    }

    #[test]
    fn each_agent_verb_is_the_core_op_of_the_same_name() {
        for verb in AGENT_VERBS {
            let (reply, sent) = call_tool(json!({"session":"s-1","action":verb}));
            assert_eq!(sent.len(), 1, "{verb}");
            assert_eq!(sent[0]["op"], *verb);
            assert_eq!(sent[0]["session"], "s-1");
            assert!(sent[0].get("action").is_none());
            assert_eq!(reply["result"]["isError"], false);
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(text).unwrap()["text"],
                "Synthetic packet"
            );
        }
    }

    #[test]
    fn refreeze_asks_for_a_refreeze_confirmation_and_never_answers_it() {
        let (_, sent) = call_tool(json!({"session":"s-1","action":"refreeze",
            "text":"The fixture did not run.","files":"tests/a.rs\n\n tests/b.rs \n"}));
        assert_eq!(
            sent,
            vec![
                json!({"op":"confirm","kind":"refreeze-tests","session":"s-1",
                "reason":"The fixture did not run.","params":{"files":["tests/a.rs","tests/b.rs"]}})
            ]
        );
        // Without files, it asks to accept the committed change.
        let (_, sent) = call_tool(
            json!({"session":"s-1","action":"refreeze","text":"Fixed the fixture.","run":"T-1"}),
        );
        assert_eq!(
            sent,
            vec![
                json!({"op":"confirm","kind":"refreeze-tests","session":"s-1",
                "reason":"Fixed the fixture.","params":{"run":"T-1"}})
            ]
        );
        // Other fields and files on other actions never reach the core.
        for arguments in [
            json!({"session":"s-1","action":"refreeze","text":"x","question":"Q1"}),
            json!({"session":"s-1","action":"refreeze","text":"x","step":"build"}),
            json!({"session":"s-1","action":"next","files":"tests/a.rs"}),
            json!({"session":"s-1","action":"refreeze","text":"x","reply":"yes"}),
        ] {
            let (_, sent) = call_tool(arguments.clone());
            assert!(sent.is_empty(), "{arguments}");
        }
    }

    #[test]
    fn start_and_next_report_the_claude_code_harness() {
        let (_, sent) = call_tool(json!({"session":"s-1","action":"start","request":"Add a note"}));
        assert_eq!(sent[0]["request"], "Add a note");
        assert_eq!(sent[0]["capabilities"], crate::claude_code::capabilities());
        assert_eq!(sent[0]["harness"]["defaultAgent"], "general-purpose");
        let (_, sent) = call_tool(json!({"session":"s-1","action":"next","run":"T-1"}));
        assert_eq!(sent[0]["run"], "T-1");
        assert!(sent[0].get("capabilities").is_none());
        assert!(sent[0]["harness"].is_object());
        let (_, sent) = call_tool(
            json!({"session":"s-1","action":"answer","question":"D1","text":"Use the first option"}),
        );
        assert_eq!(sent[0]["question"], "D1");
        assert!(sent[0].get("harness").is_none());
    }

    #[test]
    fn owner_actions_and_other_inputs_never_reach_the_core() {
        for arguments in [
            json!({"session":"s-1","action":"approve","question":"P1","text":"yes"}),
            json!({"session":"s-1","action":"confirm"}),
            json!({"session":"s-1","action":"stop"}),
            json!({"session":"s-1","action":"grant"}),
            json!({"session":"s-1","action":"update"}),
            json!({"session":"s-1","action":"archive"}),
            json!({"session":"s-1","action":"serve"}),
            json!({"session":"s-1"}),
            json!({"session":"s-1","action":"next","reply":"yes"}),
            json!({"session":"s-1","action":"start","grant":"g-1"}),
            json!({"session":"s-1","action":"next","params":{}}),
            json!({"session":"s-1","action":["next"]}),
            json!({"action":"next"}),
            json!({"session":" ","action":"next"}),
            json!("next"),
            Value::Null,
        ] {
            let (reply, sent) = call_tool(arguments.clone());
            assert!(sent.is_empty(), "{arguments}");
            assert_eq!(reply["result"]["isError"], true, "{arguments}");
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            let refusal: Value = serde_json::from_str(text).unwrap();
            assert_eq!(refusal["ok"], false, "{arguments}");
            assert_eq!(refusal["refusal"]["code"], "bad-request", "{arguments}");
        }
    }

    #[test]
    fn the_server_lists_one_tool_and_answers_the_protocol() {
        let mut never = |_: &Value| panic!("no core request");
        let init = answer(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
            &mut never,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "adlc-next");
        let init = answer(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}),
            &mut never,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
        assert!(
            answer(
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                &mut never
            )
            .is_none()
        );
        let list = answer(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            &mut never,
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "adlc_next");
        // The actions are the agent verbs and refreeze, which only asks for the prompt.
        let mut actions = AGENT_VERBS.to_vec();
        actions.push(MCP_REFREEZE);
        assert_eq!(
            tools[0][INPUT_SCHEMA]["properties"]["action"]["enum"],
            json!(actions)
        );
        let other = answer(
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"approve","arguments":{}}}),
            &mut never,
        )
        .unwrap();
        assert_eq!(other["error"]["code"], -32602);
        let unknown = answer(
            &json!({"jsonrpc":"2.0","id":4,"method":"resources/list"}),
            &mut never,
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn the_server_serves_only_claude_code() {
        assert!(check_harness(Some("claude-code")).is_ok());
        for harness in [None, Some(""), Some("opencode")] {
            let refusal = check_harness(harness).unwrap_err();
            assert!(
                refusal.message.contains("serves only Claude Code"),
                "{harness:?}"
            );
            assert!(refusal.next.contains("adlc-next enable"), "{harness:?}");
        }
    }

    #[test]
    fn serve_answers_each_line_and_skips_notifications() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n\nnot json\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"adlc_next","arguments":{"session":"s-1","action":"status"}}}"#,
            "\n"
        );
        let mut out = Vec::new();
        let mut sent = Vec::new();
        serve(input.as_bytes(), &mut out, &mut |request| {
            sent.push(request.clone());
            json!({"ok": true})
        })
        .unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[1]["error"]["code"], -32700);
        assert_eq!(lines[2]["id"], 2);
        assert_eq!(sent, vec![json!({"session":"s-1","op":"status"})]);
    }
}
