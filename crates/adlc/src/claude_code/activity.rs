//! The last tool call and the last turn end of a Claude Code session. The `pre-tool-use`,
//! `post-tool-use` and `stop` hooks stamp them, and the dashboard reads them to show
//! whether the session is busy (contract §8). The stamps are notes only: no gate reads them.

use serde_json::{Value, json};
use std::path::Path;

/// What a hook stamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stamp {
    /// A tool call starts or ends.
    Tool,
    /// The session ends its turn.
    Stop,
}

impl Stamp {
    /// The stamp of a hook event, or `None` for an event that stamps nothing.
    pub fn of_event(event: &str) -> Option<Self> {
        match event {
            "pre-tool-use" | "post-tool-use" => Some(Self::Tool),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Stop => "stop",
        }
    }
}

/// A tool call older than this, with no turn end after it, does not make the session busy:
/// Claude Code was most likely stopped before its turn ended.
pub const BUSY_FOR_MS: u64 = 30 * 60 * 1000;

/// The Claude Code session that a hook stamps. A subagent's child session
/// `<session_id>:<agent_id>` runs in the process of `<session_id>`, so it stamps that one.
pub fn stamped_session(session: &str) -> &str {
    session.split(':').next().unwrap_or(session)
}

/// Stamps `now`, in Unix milliseconds, for `session` in `common_dir`. A failure changes
/// nothing else, because the stamps are notes only.
pub fn stamp(common_dir: &Path, session: &str, stamp: Stamp, now: u64) {
    let path = crate::launch_env::activity_file(common_dir, stamped_session(session));
    let mut stamps = read(&path).unwrap_or_else(|| json!({}));
    stamps[stamp.field()] = json!(now);
    if let Some(dir) = path.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let _ = adlc_evidence::write_atomic(&path, stamps.to_string().as_bytes());
    }
}

/// Whether `session` is busy at `now`: its last tool call is newer than its last turn end
/// and not older than [`BUSY_FOR_MS`]. `None` means the hooks stamped nothing for it.
pub fn busy(common_dir: &Path, session: &str, now: u64) -> Option<bool> {
    let stamps = read(&crate::launch_env::activity_file(
        common_dir,
        stamped_session(session),
    ))?;
    let tool = stamps["tool"].as_u64();
    let stop = stamps["stop"].as_u64();
    if tool.is_none() && stop.is_none() {
        return None;
    }
    Some(
        tool.is_some_and(|tool| {
            tool > stop.unwrap_or(0) && now.saturating_sub(tool) <= BUSY_FOR_MS
        }),
    )
}

fn read(path: &Path) -> Option<Value> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > 4096 {
        return None;
    }
    serde_json::from_slice::<Value>(&std::fs::read(path).ok()?)
        .ok()
        .filter(Value::is_object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_follows_the_last_tool_call_and_the_last_turn_end() {
        let minute = 60 * 1000;
        // (stamps in order as (stamp, time), now, expected busy)
        type Row = (&'static [(Stamp, u64)], u64, Option<bool>);
        let table: &[Row] = &[
            (&[], 0, None),
            (&[(Stamp::Tool, 10)], 11, Some(true)),
            (&[(Stamp::Tool, 10), (Stamp::Stop, 20)], 21, Some(false)),
            (&[(Stamp::Stop, 20), (Stamp::Tool, 30)], 31, Some(true)),
            (&[(Stamp::Stop, 20)], 21, Some(false)),
            // A tool call with no turn end for over 30 minutes is not busy.
            (&[(Stamp::Tool, 10)], 10 + 31 * minute, Some(false)),
        ];
        for (stamps, now, expected) in table {
            let dir = crate::testutil::temp_dir("activity");
            for (kind, at) in *stamps {
                stamp(&dir, "s:agent", *kind, *at);
            }
            assert_eq!(busy(&dir, "s", *now), *expected, "{stamps:?} at {now}");
        }
    }

    #[test]
    fn hook_events_map_to_stamps() {
        for (event, expected) in [
            ("pre-tool-use", Some(Stamp::Tool)),
            ("post-tool-use", Some(Stamp::Tool)),
            ("stop", Some(Stamp::Stop)),
            ("session-start", None),
        ] {
            assert_eq!(Stamp::of_event(event), expected, "{event}");
        }
    }
}
