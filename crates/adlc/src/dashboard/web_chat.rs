//! Pages of a run's whole chat, for the conversation panel of the web view. Unlike the
//! terminal's Chat section, a page keeps each message's full text, its model, its thinking and a
//! summary of its tool calls. Best effort: every failure means "not known".
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// The most messages that one page holds.
pub const MOST: usize = 60;

/// One page of a chat, oldest message first.
#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub messages: Vec<Message>,
    /// The cursor of the page of older messages, when there may be one.
    pub older: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    /// `you` for the owner, `agent` for the agent.
    pub speaker: &'static str,
    /// Unix milliseconds. Zero when unknown.
    pub at: u64,
    /// The full text, as Markdown. Control and direction characters are made spaces.
    pub text: String,
    /// The model that wrote the message, such as `anthropic/claude-opus-4-6`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The agent that wrote the message, such as `build`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub thinking: Vec<Thought>,
    pub tools: Vec<Tool>,
    /// One line about the tool calls, such as `Edited a.rs and b.rs · tests passed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The agent still writes this message.
    pub working: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Thought {
    pub text: String,
    /// How long the model thought, when known.
    pub ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tool {
    pub name: String,
    /// The file, command or pattern that the call used.
    pub detail: String,
    /// `edit`, `read`, `run` or `other`.
    pub kind: &'static str,
    /// `Some(true)` when the call succeeded, `Some(false)` when it failed, `None` while it runs.
    pub ok: Option<bool>,
    #[serde(skip)]
    id: String,
}

/// `text` with control and direction characters made spaces. Line ends and tabs stay, so the
/// Markdown keeps its shape.
pub fn keep(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => ' ',
            c => c,
        })
        .collect()
}

fn kind(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    if [
        "edit",
        "write",
        "patch",
        "multiedit",
        "str_replace",
        "notebookedit",
    ]
    .iter()
    .any(|word| name.contains(word))
    {
        "edit"
    } else if ["read", "view"].iter().any(|word| name.contains(word)) {
        "read"
    } else if ["bash", "shell", "exec", "run", "command"]
        .iter()
        .any(|word| name.contains(word))
    {
        "run"
    } else {
        "other"
    }
}

fn detail(input: &Value) -> String {
    let input = match input {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::String(text.clone())),
        other => other.clone(),
    };
    let text = [
        "filePath",
        "file_path",
        "path",
        "file",
        "command",
        "pattern",
        "url",
        "query",
    ]
    .iter()
    .find_map(|key| input[key].as_str())
    .or_else(|| input.as_str())
    .or_else(|| {
        input
            .as_object()
            .and_then(|map| map.values().find_map(Value::as_str))
    })
    .unwrap_or_default();
    let first = text.lines().next().unwrap_or_default();
    let mut detail: String = keep(first).chars().take(160).collect();
    if first.chars().count() > 160 || text.lines().nth(1).is_some() {
        detail.push('…');
    }
    detail
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches('…')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// One line about `tools`, or `None` without tools.
pub fn summary(tools: &[Tool]) -> Option<String> {
    if tools.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    let mut edited: Vec<&str> = Vec::new();
    for tool in tools.iter().filter(|tool| tool.kind == "edit") {
        let name = file_name(&tool.detail);
        if !name.is_empty() && !edited.contains(&name) {
            edited.push(name);
        }
    }
    match edited.as_slice() {
        [] => {}
        [one] => parts.push(format!("edited {one}")),
        [one, two] => parts.push(format!("edited {one} and {two}")),
        [one, two, rest @ ..] => parts.push(format!("edited {one}, {two} and {} more", rest.len())),
    }
    let runs: Vec<&Tool> = tools.iter().filter(|tool| tool.kind == "run").collect();
    let tests: Vec<&&Tool> = runs
        .iter()
        .filter(|tool| tool.detail.contains("test"))
        .collect();
    let commands = runs.len() - tests.len();
    if commands > 0 {
        parts.push(format!(
            "ran {commands} command{}",
            if commands == 1 { "" } else { "s" }
        ));
    }
    if !tests.is_empty() {
        if tests.iter().any(|tool| tool.ok == Some(false)) {
            parts.push("tests failed".into());
        } else if tests.iter().all(|tool| tool.ok == Some(true)) {
            parts.push("tests passed".into());
        } else {
            parts.push("tests running".into());
        }
    }
    let reads = tools.iter().filter(|tool| tool.kind == "read").count();
    if reads > 0 {
        parts.push(format!(
            "read {reads} file{}",
            if reads == 1 { "" } else { "s" }
        ));
    }
    let other = tools.iter().filter(|tool| tool.kind == "other").count();
    if other > 0 {
        parts.push(format!(
            "used {other} other tool{}",
            if other == 1 { "" } else { "s" }
        ));
    }
    let mut line = parts.join(" · ");
    if let Some(first) = line.get(..1) {
        line = format!("{}{}", first.to_uppercase(), &line[1..]);
    }
    Some(line)
}

/// Join each run of agent messages into one, as the owner reads one answer: an agent writes a
/// message for each turn of its tool loop.
fn join(messages: Vec<Message>) -> Vec<Message> {
    let mut joined: Vec<Message> = Vec::new();
    for message in messages {
        match joined.last_mut() {
            Some(last) if last.speaker == "agent" && message.speaker == "agent" => {
                if !message.text.trim().is_empty() {
                    if !last.text.trim().is_empty() {
                        last.text.push_str("\n\n");
                    }
                    last.text.push_str(&message.text);
                }
                last.at = last.at.max(message.at);
                last.model = message.model.or(last.model.take());
                last.agent = message.agent.or(last.agent.take());
                last.thinking.extend(message.thinking);
                last.tools.extend(message.tools);
                last.working = message.working;
            }
            _ => joined.push(message),
        }
    }
    for message in &mut joined {
        message.summary = summary(&message.tools);
    }
    // A turn of only tool calls and thinking still shows, so the owner sees the work.
    joined
        .into_iter()
        .filter(|message| {
            !message.text.trim().is_empty()
                || !message.tools.is_empty()
                || !message.thinking.is_empty()
                || message.working
        })
        .collect()
}

/// The messages of an OpenCode `GET /api/session/{id}/message` reply, newest first.
pub fn from_opencode(reply: &Value) -> Option<Page> {
    let data = reply.get("data")?.as_array()?;
    let mut messages: Vec<Message> = data
        .iter()
        .rev()
        .filter_map(|message| {
            let id = message["id"].as_str().unwrap_or_default().to_owned();
            let at = message["time"]["created"].as_u64().unwrap_or(0);
            match message["type"].as_str()? {
                "user" => Some(Message {
                    id,
                    speaker: "you",
                    at,
                    text: keep(message["text"].as_str().unwrap_or_default()),
                    model: None,
                    agent: None,
                    thinking: vec![],
                    tools: vec![],
                    summary: None,
                    working: false,
                }),
                "assistant" => {
                    let parts = message["content"].as_array().cloned().unwrap_or_default();
                    let text: Vec<String> = parts
                        .iter()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str().map(keep))
                        .collect();
                    let thinking = parts
                        .iter()
                        .filter(|part| part["type"] == "reasoning")
                        .filter_map(|part| {
                            let text = keep(part["text"].as_str()?);
                            (!text.trim().is_empty()).then(|| Thought {
                                text,
                                ms: part["time"]["completed"]
                                    .as_u64()
                                    .zip(part["time"]["created"].as_u64())
                                    .map(|(end, start)| end.saturating_sub(start)),
                            })
                        })
                        .collect();
                    let tools = parts
                        .iter()
                        .filter(|part| part["type"] == "tool")
                        .map(|part| {
                            let name = part["name"].as_str().unwrap_or("tool").to_owned();
                            let state = &part["state"];
                            let ok = match state["status"].as_str() {
                                Some("completed") => Some(
                                    state["metadata"]["exit"]
                                        .as_i64()
                                        .is_none_or(|exit| exit == 0),
                                ),
                                Some("error") => Some(false),
                                _ => None,
                            };
                            Tool {
                                kind: kind(&name),
                                detail: detail(&state["input"]),
                                name,
                                ok,
                                id: part["id"].as_str().unwrap_or_default().to_owned(),
                            }
                        })
                        .collect();
                    let model = &message["model"];
                    let model = match (model["providerID"].as_str(), model["id"].as_str()) {
                        (Some(provider), Some(id)) => Some(format!("{provider}/{id}")),
                        (None, Some(id)) => Some(id.to_owned()),
                        _ => None,
                    };
                    Some(Message {
                        id,
                        speaker: "agent",
                        at: message["time"]["completed"].as_u64().unwrap_or(at),
                        text: text.join("\n\n"),
                        model,
                        agent: message["agent"].as_str().map(keep),
                        thinking,
                        tools,
                        summary: None,
                        working: message["time"]["completed"].is_null(),
                    })
                }
                _ => None,
            }
        })
        .collect();
    messages = join(messages);
    Some(Page {
        messages,
        older: reply["cursor"]["next"]
            .as_str()
            .filter(|_| !data.is_empty())
            .map(str::to_owned),
    })
}

/// All messages of a Claude Code transcript of `session`, oldest first.
pub fn from_transcript(bytes: &[u8], session: &str) -> Vec<Message> {
    let text = String::from_utf8_lossy(bytes);
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    let mut messages: Vec<Message> = Vec::new();
    let mut results: BTreeMap<String, bool> = BTreeMap::new();
    for (index, line) in complete.split('\n').enumerate() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["sessionId"]
            .as_str()
            .is_some_and(|other| other != session)
            || entry["isSidechain"] == true
            || entry["isMeta"] == true
        {
            continue;
        }
        let at = entry["timestamp"]
            .as_str()
            .and_then(|time| time.parse::<jiff::Timestamp>().ok())
            .and_then(|time| u64::try_from(time.as_millisecond()).ok())
            .unwrap_or(0);
        let id = entry["uuid"]
            .as_str()
            .map_or_else(|| format!("line-{index}"), str::to_owned);
        let content = &entry["message"]["content"];
        match entry["type"].as_str() {
            Some("user") => {
                let text = match content {
                    Value::String(text) => Some(text.clone()),
                    Value::Array(parts) => {
                        for part in parts.iter().filter(|part| part["type"] == "tool_result") {
                            if let Some(id) = part["tool_use_id"].as_str() {
                                results.insert(id.to_owned(), part["is_error"] != true);
                            }
                        }
                        let texts: Vec<&str> = parts
                            .iter()
                            .filter(|part| part["type"] == "text")
                            .filter_map(|part| part["text"].as_str())
                            .collect();
                        (!texts.is_empty()).then(|| texts.join("\n\n"))
                    }
                    _ => None,
                };
                if let Some(text) = text {
                    messages.push(Message {
                        id,
                        speaker: "you",
                        at,
                        text: keep(&text),
                        model: None,
                        agent: None,
                        thinking: vec![],
                        tools: vec![],
                        summary: None,
                        working: false,
                    });
                }
            }
            Some("assistant") => {
                let parts = content.as_array().cloned().unwrap_or_default();
                let text: Vec<String> = parts
                    .iter()
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str().map(keep))
                    .collect();
                let thinking = parts
                    .iter()
                    .filter(|part| part["type"] == "thinking")
                    .map(|part| Thought {
                        text: keep(part["thinking"].as_str().unwrap_or_default()),
                        ms: None,
                    })
                    .collect();
                let tools = parts
                    .iter()
                    .filter(|part| part["type"] == "tool_use")
                    .map(|part| {
                        let name = part["name"].as_str().unwrap_or("tool").to_owned();
                        Tool {
                            kind: kind(&name),
                            detail: detail(&part["input"]),
                            name,
                            ok: None,
                            id: part["id"].as_str().unwrap_or_default().to_owned(),
                        }
                    })
                    .collect();
                messages.push(Message {
                    id,
                    speaker: "agent",
                    at,
                    text: text.join("\n\n"),
                    model: entry["message"]["model"].as_str().map(keep),
                    agent: None,
                    thinking,
                    tools,
                    summary: None,
                    working: false,
                });
            }
            _ => {}
        }
    }
    for message in &mut messages {
        for tool in &mut message.tools {
            tool.ok = results.get(&tool.id).copied();
        }
    }
    join(messages)
}

/// The page of `messages` that ends `skip` messages before the newest.
pub fn page_of(messages: Vec<Message>, skip: usize, limit: usize) -> Page {
    let end = messages.len().saturating_sub(skip);
    let start = end.saturating_sub(limit);
    Page {
        older: (start > 0).then(|| (skip + (end - start)).to_string()),
        messages: messages[start..end].to_vec(),
    }
}

/// A page of the Claude Code session `session` of the repository `common_dir`.
pub fn claude_code(
    common_dir: &Path,
    session: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Option<Page> {
    let session = super::claude_code::session(session);
    let transcript = crate::launch_env::recorded_transcript(common_dir, session).ok()?;
    let meta = std::fs::symlink_metadata(&transcript).ok()?;
    if !meta.file_type().is_file()
        || meta.len() > crate::claude_code::transcript::MAX_TRANSCRIPT_BYTES
        || crate::claude_code::transcript::check_path(&transcript, session).is_err()
    {
        return None;
    }
    let bytes = std::fs::read(&transcript).ok()?;
    let skip = cursor.and_then(|cursor| cursor.parse().ok()).unwrap_or(0);
    Some(page_of(from_transcript(&bytes, session), skip, limit))
}

/// A page of the chat of `row`: OpenCode rows from the OpenCode server, Claude Code rows from
/// their transcripts.
pub fn load(row: &super::Row, cursor: Option<&str>, limit: usize) -> Option<Page> {
    let limit = limit.clamp(1, MOST);
    if row.session.open.trim().is_empty() {
        return None;
    }
    if row.harness == Some(crate::claude_code::HARNESS) {
        claude_code(&row.common_dir, &row.session.open, cursor, limit)
    } else {
        let mut server = super::opencode::server()?;
        server.patient();
        // One raw page holds a few agent rows; ask for the server's largest raw page, so the
        // joined page shows several turns.
        const RAW: usize = 200;
        let reply = server.messages_page(&row.session.open, RAW, cursor)?;
        from_opencode(&reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn opencode_turns_join_and_keep_model_thinking_and_tools() {
        let reply = json!({
            "data": [
                {"id":"m3","type":"assistant","agent":"build","model":{"providerID":"p","id":"m-1"},
                 "time":{"created":30,"completed":40},
                 "content":[{"type":"text","text":"Done.\n\n- one"},
                            {"type":"tool","id":"t2","name":"shell","state":{"status":"completed","input":{"command":"cargo nextest run -p x test_a"},"metadata":{"exit":0}}}]},
                {"id":"m2","type":"assistant","agent":"build","model":{"providerID":"p","id":"m-1"},
                 "time":{"created":20,"completed":25},
                 "content":[{"type":"reasoning","text":"Think","time":{"created":20,"completed":29}},
                            {"type":"tool","id":"t1","name":"edit","state":{"status":"completed","input":{"filePath":"/r/src/a.rs"}}}]},
                {"id":"m1","type":"user","time":{"created":10},"text":"Do it"},
                {"id":"m0","type":"synthetic","time":{"created":5},"text":"hidden"}
            ],
            "cursor":{"next":"older"}
        });
        let page = from_opencode(&reply).unwrap();
        assert_eq!(page.older.as_deref(), Some("older"));
        assert_eq!(page.messages.len(), 2);
        assert_eq!(page.messages[0].speaker, "you");
        let agent = &page.messages[1];
        assert_eq!(agent.text, "Done.\n\n- one");
        assert_eq!(agent.model.as_deref(), Some("p/m-1"));
        assert_eq!(agent.agent.as_deref(), Some("build"));
        assert_eq!(agent.thinking[0].ms, Some(9));
        assert_eq!(agent.summary.as_deref(), Some("Edited a.rs · tests passed"));
    }

    #[test]
    fn transcript_pages_count_from_the_newest_message() {
        let lines = [
            json!({"type":"user","sessionId":"s","uuid":"u1","message":{"content":"Hi"}}),
            json!({"type":"assistant","sessionId":"s","uuid":"a1","message":{"model":"claude-x","content":[{"type":"thinking","thinking":"hm"},{"type":"tool_use","id":"t","name":"Bash","input":{"command":"ls"}}]}}),
            json!({"type":"user","sessionId":"s","uuid":"r1","message":{"content":[{"type":"tool_result","tool_use_id":"t","is_error":true}]}}),
            json!({"type":"assistant","sessionId":"s","uuid":"a2","message":{"model":"claude-x","content":[{"type":"text","text":"Done"}]}}),
            json!({"type":"user","sessionId":"other","uuid":"o","message":{"content":"Not mine"}}),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let messages = from_transcript(text.as_bytes(), "s");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].text, "Done");
        assert_eq!(messages[1].model.as_deref(), Some("claude-x"));
        assert_eq!(messages[1].tools[0].ok, Some(false));
        assert_eq!(messages[1].summary.as_deref(), Some("Ran 1 command"));
        let page = page_of(messages, 0, 1);
        assert_eq!(page.messages[0].text, "Done");
        assert_eq!(page.older.as_deref(), Some("1"));
    }
}
