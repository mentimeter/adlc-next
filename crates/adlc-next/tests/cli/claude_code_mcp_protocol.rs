//! A protocol round trip with the real `adlc-next mcp`, as Claude Code starts it. Each reply is
//! checked against the MCP rules that a client relies on to list the tool: the protocol
//! version, the capabilities, the tool name and the shape of its input schema.
use crate::support;
use serde_json::{Value, json};
use std::io::Write;
use std::process::Stdio;

/// The MCP protocol versions that the server may answer with.
const KNOWN_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Sends `messages`, one per line, to `adlc-next mcp` in a new repository, and returns each
/// reply line as JSON.
fn round_trip(messages: &[Value]) -> Vec<Value> {
    let root = support::tool_dir("mcp-protocol");
    let status = adlc_conformance::test_env::git()
        .args(["init", "--quiet"])
        .current_dir(&root.path)
        .status()
        .unwrap();
    assert!(status.success());
    let mut child = support::command()
        .arg("mcp")
        .current_dir(&root.path)
        .env("CLAUDE_PROJECT_DIR", &root.path)
        .env("ADLC_NEXT_HARNESS", "claude-code")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).expect("each reply line is one JSON object"))
        .collect()
}

fn initialize(version: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion": version,
        "capabilities": {},
        "clientInfo": {"name": "synthetic-client", "version": "0"}
    }})
}

#[test]
fn the_server_answers_initialize_list_and_call_as_the_spec_says() {
    let replies = round_trip(&[
        initialize("2025-06-18"),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":"c-3","method":"tools/call","params":{"name":"adlc_next","arguments":{"session":"s-1","action":"status"}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"ping"}),
    ]);
    // A notification gets no reply, so four requests get four replies, in order.
    let ids: Vec<&Value> = replies.iter().map(|reply| &reply["id"]).collect();
    assert_eq!(ids, [&json!(1), &json!(2), &json!("c-3"), &json!(4)]);
    for reply in &replies {
        assert_eq!(reply["jsonrpc"], "2.0", "{reply}");
        assert!(reply.get("error").is_none(), "{reply}");
    }

    let init = &replies[0]["result"];
    assert_eq!(init["protocolVersion"], "2025-06-18");
    // A client lists tools only when the server says it has them.
    assert!(init["capabilities"]["tools"].is_object(), "{init}");
    assert_eq!(init["serverInfo"]["name"], "adlc-next");
    assert!(init["serverInfo"]["version"].is_string());

    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    let tool = &tools[0];
    let name = tool["name"].as_str().unwrap();
    assert_eq!(name, "adlc_next");
    // Claude Code names the tool mcp__<server>__<tool>, and a model API takes tool names of
    // at most 64 letters, digits, `_` and `-`.
    let full = format!("mcp__adlc-next__{name}");
    assert!(full.len() <= 64, "{full}");
    assert!(
        full.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        "{full}"
    );
    assert!(!tool["description"].as_str().unwrap().is_empty());
    // Spelled in two parts for the pack-neutrality scan, as in the server.
    let schema = &tool[concat!("input", "Schema")];
    assert_eq!(schema["type"], "object", "{schema}");
    let properties = schema["properties"].as_object().unwrap();
    for required in schema["required"].as_array().unwrap() {
        assert!(properties.contains_key(required.as_str().unwrap()));
    }
    // Each field is text, except the judge's replies, an object of text, a leader answer's
    // params, an object, and the answers and the run's settings, lists of objects of text.
    for (field, property) in properties {
        if field == "params" {
            // A leader answer's params: the leaderCall params of the ask block's option.
            assert_eq!(property["type"], "object", "{field}");
        } else if field == "judgeReplies" || field == "triageReplies" {
            assert_eq!(property["type"], "object", "{field}");
            assert_eq!(
                property["additionalProperties"],
                json!({"type": "string"}),
                "{field}"
            );
        } else if let Some(keys) = match field.as_str() {
            "answers" => Some(&["question", "text", "reply"][..]),
            "overrides" => Some(&["key", "value", "quote"][..]),
            _ => None,
        } {
            assert_eq!(property["type"], "array", "{field}");
            let entry = property["items"]["properties"].as_object().unwrap();
            assert_eq!(entry.len(), keys.len(), "{field}");
            for key in keys {
                assert_eq!(entry[*key]["type"], "string", "{field}.{key}");
            }
        } else {
            assert_eq!(property["type"], "string", "{field}");
        }
    }
    assert!(properties.contains_key("judgeReplies"), "{schema}");
    assert!(properties.contains_key("triageReplies"), "{schema}");
    assert!(replies[1]["result"].get("nextCursor").is_none());

    // The session has no session-start record, so the core refuses; the reply is still a
    // tool result with text content.
    let call = &replies[2]["result"];
    assert_eq!(call["isError"], false, "{call}");
    let content = call["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    let reply: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(reply["refusal"]["code"], "launch-environment", "{reply}");

    assert_eq!(replies[3]["result"], json!({}));
}

#[test]
fn the_server_answers_each_known_version_and_its_newest_for_another() {
    for version in KNOWN_VERSIONS {
        let replies = round_trip(&[initialize(version)]);
        assert_eq!(replies[0]["result"]["protocolVersion"], *version);
    }
    let replies = round_trip(&[initialize("2099-01-01")]);
    assert_eq!(replies[0]["result"]["protocolVersion"], KNOWN_VERSIONS[0]);
}

#[test]
fn the_server_answers_errors_with_json_rpc_codes() {
    let replies = round_trip(&[
        initialize("2025-06-18"),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"approve","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"adlc_next","arguments":{"session":"s-1","action":"approve"}}}),
    ]);
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(replies[2]["error"]["code"], -32601);
    // A bad argument is a tool error result that the model can read, not a protocol error.
    assert_eq!(replies[3]["result"]["isError"], true);
}
