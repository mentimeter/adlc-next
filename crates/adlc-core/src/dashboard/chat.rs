//! The last messages of a run's session, for the Chat section of an expanded live row. Best
//! effort: every failure means "not known" and never stops the dashboard.
//!
//! - OpenCode messages come from the OpenCode server ([`super::opencode`]).
//! - Claude Code messages come from the session's transcript.
use serde_json::Value;
use std::path::Path;

/// The most messages that the Chat section shows.
pub const MOST: usize = 4;
/// The messages that the Chat section shows until the owner opens it with Right.
pub const FEW: usize = 2;
/// The most rows that load their chat at one time.
pub const MOST_ROWS: usize = 10;
/// The characters of a message that a Chat line shows.
pub const SHOWN: usize = 150;
/// The characters of a message that a Chat line shows while the Chat section is open.
pub const SHOWN_OPEN: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    /// The owner typed the message.
    You,
    Agent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub speaker: Speaker,
    /// Unix milliseconds. Zero when unknown.
    pub at: u64,
    /// The text, with control characters made spaces.
    pub text: String,
}

/// The last messages of a session, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chat {
    pub messages: Vec<Message>,
}

impl Chat {
    /// The last agent message.
    pub fn last_agent(&self) -> Option<&Message> {
        self.messages
            .iter()
            .rev()
            .find(|message| message.speaker == Speaker::Agent)
    }

    /// The last `count` messages, oldest first.
    pub fn last(&self, count: usize) -> &[Message] {
        &self.messages[self.messages.len().saturating_sub(count)..]
    }
}

/// `text` with control characters made spaces and runs of white space made one space.
pub fn clean(text: &str) -> String {
    super::width::clean(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Keep the messages that the Chat section shows: the owner's messages other than the
/// request, and the agent messages with text. At most [`MOST`], oldest first.
fn finish(mut messages: Vec<Message>, request: &str) -> Chat {
    let request = clean(request);
    messages.retain(|message| {
        let echo = message.speaker == Speaker::You && message.text == request;
        !message.text.is_empty() && !echo
    });
    let start = messages.len().saturating_sub(MOST);
    Chat {
        messages: messages.split_off(start),
    }
}

/// The messages of an OpenCode `GET /api/session/{id}/message` reply, newest first or oldest
/// first as `newest_first` says.
///
/// - A `user` message is the owner's. Its text is `text`.
/// - An `assistant` message is the agent's. Its text is the `text` parts of `content`.
///   Reasoning and tool parts are left out.
/// - A `synthetic` message, and any other type, is left out: ADLC or a plugin wrote it.
pub fn from_opencode(reply: &Value, newest_first: bool, request: &str) -> Option<Chat> {
    let data = reply.get("data")?.as_array()?;
    let mut messages: Vec<Message> = data
        .iter()
        .filter_map(|message| {
            let at = message["time"]["created"].as_u64().unwrap_or(0);
            match message["type"].as_str()? {
                "user" => Some(Message {
                    speaker: Speaker::You,
                    at,
                    text: clean(message["text"].as_str()?),
                }),
                "assistant" => {
                    let text: Vec<&str> = message["content"]
                        .as_array()?
                        .iter()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str())
                        .collect();
                    Some(Message {
                        speaker: Speaker::Agent,
                        at: message["time"]["completed"].as_u64().unwrap_or(at),
                        text: clean(&text.join(" ")),
                    })
                }
                _ => None,
            }
        })
        .collect();
    if newest_first {
        messages.reverse();
    }
    Some(finish(messages, request))
}

/// The messages of a Claude Code transcript of `session`.
///
/// - Each complete line is one JSON object. A line of another session, of a subagent
///   (`isSidechain`) or marked `isMeta` is left out.
/// - A `user` line is the owner's when its content is text. A tool result is not.
/// - An `assistant` line gives the `text` parts of its content. Claude Code writes a message
///   in parts that share `message.id`, so parts of one message join.
pub fn from_transcript(bytes: &[u8], session: &str, request: &str) -> Chat {
    let text = String::from_utf8_lossy(bytes);
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    let mut messages: Vec<Message> = Vec::new();
    let mut last_id: Option<String> = None;
    for line in complete.split('\n') {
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
        let content = &entry["message"]["content"];
        match entry["type"].as_str() {
            Some("user") => {
                let text = match content {
                    Value::String(text) => Some(text.clone()),
                    Value::Array(parts) if parts.iter().all(|part| part["type"] == "text") => Some(
                        parts
                            .iter()
                            .filter_map(|part| part["text"].as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                    _ => None,
                };
                if let Some(text) = text {
                    messages.push(Message {
                        speaker: Speaker::You,
                        at,
                        text: clean(&text),
                    });
                }
                last_id = None;
            }
            Some("assistant") => {
                let text = content
                    .as_array()
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|part| part["type"] == "text")
                            .filter_map(|part| part["text"].as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let id = entry["message"]["id"].as_str().map(str::to_owned);
                let text = clean(&text);
                match messages.last_mut() {
                    Some(last)
                        if id.is_some() && id == last_id && last.speaker == Speaker::Agent =>
                    {
                        if !text.is_empty() {
                            if !last.text.is_empty() {
                                last.text.push(' ');
                            }
                            last.text.push_str(&text);
                        }
                        last.at = last.at.max(at);
                    }
                    _ => messages.push(Message {
                        speaker: Speaker::Agent,
                        at,
                        text,
                    }),
                }
                last_id = id;
            }
            _ => {}
        }
    }
    finish(messages, request)
}

/// The chat of a Claude Code session of the repository `common_dir`. `None` when the
/// transcript is unknown or cannot be read.
pub fn claude_code(common_dir: &Path, session: &str, request: &str) -> Option<Chat> {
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
    Some(from_transcript(&bytes, session, request))
}

/// `text` cut to `most` characters at the end, with `mark` after the cut.
pub fn cut_end(text: &str, most: usize, mark: char) -> String {
    if text.chars().count() <= most {
        return text.into();
    }
    let kept: String = text.chars().take(most.saturating_sub(1)).collect();
    let kept = match kept.rfind(' ') {
        Some(at) if at > most / 2 => &kept[..at],
        _ => &kept,
    };
    format!("{}{mark}", kept.trim_end())
}

/// `text` cut to about `most` characters in the middle: its first third, ` <mark> `, then its
/// last characters. Cuts fall at word boundaries when a word is short enough. The end of a
/// long agent message often holds its point, so it keeps the end.
pub fn cut_middle(text: &str, most: usize, mark: char) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= most {
        return text.into();
    }
    let head = most / 3;
    let tail = most.saturating_sub(head + 3);
    let mut head_end = head;
    if let Some(space) = chars[..head].iter().rposition(|c| *c == ' ')
        && space > head / 2
    {
        head_end = space;
    }
    let mut tail_start = chars.len() - tail;
    if let Some(space) = chars[tail_start..].iter().position(|c| *c == ' ')
        && space < tail / 2
    {
        tail_start += space + 1;
    }
    let head: String = chars[..head_end].iter().collect();
    let end: String = chars[tail_start..].iter().collect();
    format!("{} {mark} {}", head.trim_end(), end.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn opencode_messages_keep_the_owner_and_agent_text() {
        let reply = json!({"data":[
            {"type":"assistant","time":{"created":5,"completed":6},"content":[
                {"type":"reasoning","text":"hidden"},{"type":"text","text":"Done\nnow."},
                {"type":"tool","name":"bash"}]},
            {"type":"synthetic","time":{"created":4},"text":"ADLC step packet"},
            {"type":"assistant","time":{"created":3},"content":[{"type":"tool","name":"x"}]},
            {"type":"user","time":{"created":2},"text":"ETA?"},
            {"type":"user","time":{"created":1},"text":"Add a note"}
        ],"cursor":{}});
        let chat = from_opencode(&reply, true, "Add a note").unwrap();
        assert_eq!(
            chat.messages,
            [
                Message {
                    speaker: Speaker::You,
                    at: 2,
                    text: "ETA?".into()
                },
                Message {
                    speaker: Speaker::Agent,
                    at: 6,
                    text: "Done now.".into()
                },
            ]
        );
        assert_eq!(from_opencode(&json!({"data":{}}), true, ""), None);
    }

    #[test]
    fn transcript_messages_join_the_parts_of_one_agent_message() {
        let s = "s-1";
        let lines = [
            json!({"type":"user","sessionId":s,"timestamp":"2026-01-01T00:00:00Z","message":{"content":"Add a note"}}),
            json!({"type":"user","sessionId":s,"isMeta":true,"message":{"content":"meta"}}),
            json!({"type":"user","sessionId":s,"message":{"content":[{"type":"tool_result","content":"x"}]}}),
            json!({"type":"assistant","sessionId":s,"isSidechain":true,"message":{"id":"m0","content":[{"type":"text","text":"sub"}]}}),
            json!({"type":"assistant","sessionId":s,"message":{"id":"m1","content":[{"type":"text","text":"First"}]}}),
            json!({"type":"assistant","sessionId":s,"message":{"id":"m1","content":[{"type":"tool_use","name":"Bash"}]}}),
            json!({"type":"assistant","sessionId":s,"timestamp":"2026-01-01T00:00:02Z","message":{"id":"m1","content":[{"type":"text","text":"part."}]}}),
            json!({"type":"user","sessionId":"other","message":{"content":"elsewhere"}}),
            json!({"type":"user","sessionId":s,"message":{"content":[{"type":"text","text":"ETA?"}]}}),
        ];
        let mut bytes = lines.map(|line| line.to_string()).join("\n");
        bytes.push('\n');
        bytes.push_str(r#"{"type":"user","sessionId":"s-1","message":{"content":"partial"#);
        let chat = from_transcript(bytes.as_bytes(), s, "Add a note");
        let texts: Vec<(Speaker, &str)> = chat
            .messages
            .iter()
            .map(|m| (m.speaker, m.text.as_str()))
            .collect();
        assert_eq!(
            texts,
            [(Speaker::Agent, "First part."), (Speaker::You, "ETA?")]
        );
        assert_eq!(chat.messages[0].at, 1_767_225_602_000);
    }

    #[test]
    fn long_messages_are_cut_at_the_end_or_in_the_middle() {
        let words = |n: usize| {
            (0..n)
                .map(|i| format!("w{i:02}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // (text, most, cut at the end, cut in the middle)
        let short = words(10);
        let long = words(60);
        for (text, most, end, middle) in [
            (short.clone(), SHOWN, short.clone(), short.clone()),
            (
                long.clone(),
                SHOWN,
                format!("{}…", words(37)),
                format!("{} … {}", words(12), &long[long.len() - 95..]),
            ),
            (
                long.clone(),
                SHOWN_OPEN,
                format!("{}…", words(49)),
                format!("{} … {}", words(16), &long[long.len() - 127..]),
            ),
        ] {
            assert_eq!(cut_end(&text, most, '…'), end, "{most}");
            assert_eq!(cut_middle(&text, most, '…'), middle, "{most}");
            assert!(cut_end(&text, most, '…').chars().count() <= most);
        }
    }
}
