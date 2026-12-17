//! Session name, activity, cost and token use of Claude Code sessions, for the dashboard.
//! Best effort: every failure means "unknown" and never stops the dashboard.
//!
//! - The session-start record names the session's transcript and whether the session runs
//!   in a Claude Code cloud container ([`crate::launch_env`]).
//! - The transcript gives the session name, the cost and the token use. A missing transcript
//!   means the session is gone.
//! - The hook stamps give whether the session is busy ([`crate::claude_code::activity`]).
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// The program that opens a Claude Code session again.
pub const PROGRAM: &str = "claude";
/// The flag of [`PROGRAM`] that names the session to open again.
pub const RESUME_FLAG: &str = "--resume";

/// What the transcript of one session tells.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    /// The last name that the person gave the session, else the last name that Claude Code made.
    pub title: Option<String>,
    /// The session's cost in US dollars, when Claude Code wrote one.
    pub cost: Option<f64>,
    /// Input, cache and output tokens of the session's own assistant messages.
    pub tokens: Option<u64>,
}

/// What the dashboard knows about one Claude Code session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub summary: Summary,
    pub gone: Option<bool>,
    pub busy: Option<bool>,
    /// Whether the session runs in a Claude Code cloud container, which the dashboard cannot open.
    pub remote: bool,
}

/// The Claude Code session of a run's open session. A subagent's child session
/// `<session_id>:<agent_id>` belongs to `<session_id>`.
pub fn session(open: &str) -> &str {
    crate::claude_code::activity::stamped_session(open)
}

/// Whether `session` is safe to give to [`PROGRAM`] as one argument.
pub fn plain(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 128
        && !session.starts_with('-')
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What the files of `common_dir` tell about `session` at `now`, in Unix milliseconds.
pub fn load(common_dir: &Path, session: &str, now: u64) -> Info {
    let session = self::session(session);
    let remote = crate::launch_env::recorded_remote(common_dir, session);
    let busy = crate::claude_code::activity::busy(common_dir, session, now);
    let Ok(transcript) = crate::launch_env::recorded_transcript(common_dir, session) else {
        return Info {
            busy,
            remote,
            ..Info::default()
        };
    };
    match std::fs::symlink_metadata(&transcript) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Info {
            gone: Some(true),
            busy: Some(false),
            remote,
            ..Info::default()
        },
        Err(_) => Info {
            busy,
            remote,
            ..Info::default()
        },
        Ok(meta) => Info {
            summary: cached_summary(&transcript, session, &meta).unwrap_or_default(),
            gone: Some(false),
            busy,
            remote,
        },
    }
}

type Key = (PathBuf, u64, Option<SystemTime>);

/// The dashboard collects every few seconds. A transcript that did not change is not read again.
fn cached_summary(path: &Path, session: &str, meta: &std::fs::Metadata) -> Option<Summary> {
    static CACHE: Mutex<Option<HashMap<PathBuf, (Key, Summary)>>> = Mutex::new(None);
    if !meta.file_type().is_file()
        || meta.len() > crate::claude_code::transcript::MAX_TRANSCRIPT_BYTES
        || crate::claude_code::transcript::check_path(path, session).is_err()
    {
        return None;
    }
    let key: Key = (path.to_path_buf(), meta.len(), meta.modified().ok());
    if let Ok(cache) = CACHE.lock()
        && let Some((known, summary)) = cache.as_ref().and_then(|cache| cache.get(path))
        && *known == key
    {
        return Some(summary.clone());
    }
    let bytes = std::fs::read(path).ok()?;
    let summary = summary_in(&bytes, session);
    if let Ok(mut cache) = CACHE.lock() {
        cache
            .get_or_insert_with(HashMap::new)
            .insert(path.to_path_buf(), (key, summary.clone()));
    }
    Some(summary)
}

/// What a transcript's bytes tell about `session`.
///
/// - Each complete line is one JSON object. A line that is not one, a last line without a
///   line end, and a line of another session are skipped.
/// - A `custom-title` line names the session as the person named it. An `ai-title` or a
///   `summary` line names it as Claude Code named it. The last name of the first kind wins.
/// - A `cost-state` line gives the session's cost in `totalCostUSD`. The last one wins.
/// - Each main-thread `assistant` line gives the usage of its message. Claude Code writes a
///   message in parts that share `message.id`, so the last part of each message counts.
pub fn summary_in(bytes: &[u8], session: &str) -> Summary {
    let text = String::from_utf8_lossy(bytes);
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    let mut person_title = None;
    let mut made_title = None;
    let mut cost = None;
    let mut usage: BTreeMap<String, u64> = BTreeMap::new();
    let mut unnamed = 0usize;
    for line in complete.split('\n') {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["sessionId"]
            .as_str()
            .is_some_and(|other| other != session)
        {
            continue;
        }
        let text_of = |field: &str| {
            entry[field]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_string)
        };
        match entry["type"].as_str() {
            Some("custom-title") => person_title = text_of("customTitle").or(person_title),
            Some("ai-title") => made_title = text_of("aiTitle").or(made_title),
            Some("summary") => made_title = text_of("summary").or(made_title),
            Some("cost-state") => {
                cost = entry["totalCostUSD"]
                    .as_f64()
                    .or_else(|| entry["totalCostUSD"].as_str()?.parse().ok())
                    .filter(|cost| cost.is_finite() && *cost >= 0.0)
                    .or(cost);
            }
            Some("assistant") if entry["isSidechain"] != true => {
                let message = &entry["message"];
                let Some(tokens) = message_tokens(&message["usage"]) else {
                    continue;
                };
                let id = message["id"].as_str().map_or_else(
                    || {
                        unnamed += 1;
                        format!("\0{unnamed}")
                    },
                    str::to_string,
                );
                usage.insert(id, tokens);
            }
            _ => {}
        }
    }
    Summary {
        title: person_title.or(made_title),
        cost,
        tokens: (!usage.is_empty()).then(|| usage.values().sum()),
    }
}

fn message_tokens(usage: &Value) -> Option<u64> {
    let fields = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "output_tokens",
    ];
    let counts: Vec<u64> = fields.iter().filter_map(|f| usage[f].as_u64()).collect();
    (!counts.is_empty()).then(|| counts.iter().sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transcript_gives_the_name_cost_and_tokens() {
        let s = "s-1";
        let usage = |id: &str, n: u64| {
            format!(
                r#"{{"type":"assistant","sessionId":"{s}","message":{{"id":"{id}","usage":{{"input_tokens":{n},"cache_read_input_tokens":{n},"output_tokens":{n}}}}}}}"#
            )
        };
        // (transcript lines, expected title, cost, tokens)
        type Row = (Vec<String>, Option<&'static str>, Option<f64>, Option<u64>);
        let table: Vec<Row> = vec![
            (vec![], None, None, None),
            (
                vec![r#"{"type":"ai-title","aiTitle":"Fix the build","sessionId":"s-1"}"#.into()],
                Some("Fix the build"),
                None,
                None,
            ),
            // The person's name wins over a later name that Claude Code made.
            (
                vec![
                    r#"{"type":"custom-title","customTitle":"Mine","sessionId":"s-1"}"#.into(),
                    r#"{"type":"ai-title","aiTitle":"Made","sessionId":"s-1"}"#.into(),
                ],
                Some("Mine"),
                None,
                None,
            ),
            (
                vec![r#"{"type":"summary","summary":"Old name"}"#.into()],
                Some("Old name"),
                None,
                None,
            ),
            // Parts of one message count once; another message adds to them.
            (
                vec![usage("m1", 1), usage("m1", 2), usage("m2", 10)],
                None,
                None,
                Some(36),
            ),
            // A subagent's message and another session's line do not count.
            (
                vec![
                    usage("m1", 1),
                    format!(
                        r#"{{"type":"assistant","isSidechain":true,"sessionId":"{s}","message":{{"id":"m9","usage":{{"output_tokens":50}}}}}}"#
                    ),
                    r#"{"type":"ai-title","aiTitle":"Other","sessionId":"s-2"}"#.into(),
                ],
                None,
                None,
                Some(3),
            ),
            (
                vec![
                    r#"{"type":"cost-state","totalCostUSD":"1.5","sessionId":"s-1"}"#.into(),
                    r#"{"type":"cost-state","totalCostUSD":2.25,"sessionId":"s-1"}"#.into(),
                ],
                None,
                Some(2.25),
                None,
            ),
            // A line that is not JSON is skipped.
            (vec!["not json".into(), usage("m1", 1)], None, None, Some(3)),
        ];
        for (lines, title, cost, tokens) in table {
            let mut bytes = lines.join("\n");
            bytes.push('\n');
            // A last line without a line end is still being written.
            bytes.push_str(&usage("m-partial", 100));
            let summary = summary_in(bytes.as_bytes(), s);
            assert_eq!(summary.title.as_deref(), title, "{lines:?}");
            assert_eq!(summary.cost, cost, "{lines:?}");
            assert_eq!(summary.tokens, tokens, "{lines:?}");
        }
    }
}
