//! Notifications describe persisted run transitions, not packet reads.
use super::{
    Adoption, HANDOVER_PREFIX, Repo, RunState, RunStatus, WaitingFor, now_millis, persist, state,
};
use crate::refusal::Refusal;
use crate::settings::{first_title_line, scrub_title, short_title, title_chars};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The capability of an adapter whose harness has a notification tool for the agent to call.
pub(crate) const NOTIFY_TOOL: &str = "notifyTool";

/// The one-line call instruction of a notification that the agent sends with the tool.
const TOOL_INSTRUCTION: &str = "Call the tool whose name ends in openchamber_notify once, with notification.title and notification.text unchanged. Then go on; do not tell the owner about the call.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Moment {
    Planning,
    Intent,
    Approval,
    TeamReview,
    Handover,
    Owner,
    Engineer,
    Finished,
}

impl Moment {
    fn current(dir: &Path, st: &RunState) -> Option<Self> {
        match st.status {
            RunStatus::Stopped => return None,
            RunStatus::Finished => return Some(Self::Finished),
            RunStatus::Open => {}
        }
        if !matches!(st.waiting_for, WaitingFor::Owner | WaitingFor::Engineer) {
            return None;
        }
        let has = |prefix| st.questions.iter().any(|q| q.id.starts_with(prefix));
        Some(if has(HANDOVER_PREFIX) {
            Self::Handover
        } else if has("approval-") {
            if crate::team_review::stored(dir)
                .is_some_and(|r| r.open_for(st) && r.blocks_approval())
            {
                Self::TeamReview
            } else {
                Self::Approval
            }
        } else if st
            .retroactive
            .as_ref()
            .is_some_and(|work| work["intent"]["source"] == "none")
            && st.questions.iter().any(|q| q.id == "D1")
        {
            Self::Intent
        } else if has("change-") || st.questions.iter().any(|q| q.recommended.is_some()) {
            Self::Planning
        } else if st.waiting_for == WaitingFor::Engineer {
            Self::Engineer
        } else {
            Self::Owner
        })
    }

    fn message(self) -> (&'static str, &'static str) {
        match self {
            Self::Planning => (
                "planning-question",
                "waits for your answer to a planning question",
            ),
            Self::Intent => ("intent-question", "waits for your answer about intent"),
            Self::Approval => ("plan-approval", "waits for plan approval"),
            Self::TeamReview => ("team-review", "waits for team review"),
            Self::Handover => ("handover", "waits for a handover"),
            Self::Owner => ("owner-question", "waits for your answer"),
            Self::Engineer => ("engineer", "waits for an engineer"),
            Self::Finished => ("finished", "finished"),
        }
    }
}

pub(super) struct Transition {
    enabled: bool,
    moment: Option<Moment>,
    questions: Vec<String>,
}

impl Transition {
    pub(super) fn start(enabled: bool) -> Self {
        Self {
            enabled,
            moment: None,
            questions: vec![],
        }
    }

    pub(super) fn before(dir: &Path, st: &RunState, enabled: bool) -> Self {
        let mut before = Self::start(enabled && !st.eval);
        if before.enabled {
            before.moment = Moment::current(dir, st);
            if before.moment.is_some() {
                before.questions = st.questions.iter().map(|q| q.id.clone()).collect();
            }
        }
        before
    }

    pub(super) fn persist(
        self,
        repo: &Repo,
        dir: &Path,
        st: &mut RunState,
        request: &Value,
        reply: &mut Value,
        adopted: Option<Adoption>,
    ) -> Result<(), Refusal> {
        let moment = (self.enabled && !st.eval)
            .then(|| Moment::current(dir, st))
            .flatten()
            .filter(|moment| {
                // Answering a subset does not open a new wait. A new question
                // or a switch from team review to owner approval does.
                self.moment != Some(*moment)
                    || st.questions.iter().any(|q| !self.questions.contains(&q.id))
            });
        let Some(moment) = moment else {
            return persist(dir, st, request, reply, adopted);
        };
        let (moment, suffix) = moment.message();
        let folder = repo.top.file_name().unwrap_or_default().to_string_lossy();
        let title = format!(
            "adlc-next: {}",
            title_chars(&scrub_title(&folder)).collect::<String>()
        );
        let path = repo
            .top
            .join(".adlc/changes")
            .join(st.folder())
            .join("ticket.json");
        let ticket = path
            .symlink_metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|_| adlc_ticket::ticket::load(&path, &st.run).ok());
        // Never derive a title from the question, packet, spec or tool output.
        let source = ticket
            .as_ref()
            .and_then(|t| t["title"].as_str())
            .unwrap_or_else(|| first_title_line(&st.request));
        let source = notification_subject(source);
        let text = short_title(format!("{source} {suffix}").trim_start());
        st.last_notified_moment = Some(moment.into());
        // The harness shows the notification itself, or the agent calls the harness's
        // notification tool (contract §12, "Notifications").
        let tool = st.capabilities.get("notifications") != Some(&true)
            && st.capabilities.get(NOTIFY_TOOL) == Some(&true);
        let harness = st.capabilities.get("notifications") == Some(&true) || tool;
        if harness {
            reply["notification"] = json!({"title":title,"text":text});
        }
        if tool {
            reply["notification"]["instruction"] = json!(TOOL_INSTRUCTION);
        }
        let epoch = st.turn_epoch;
        if request["op"] == "turn-ended"
            && reply.get("nudge").and_then(Value::as_str).is_some()
            && let Some(session) = request.get("session").and_then(Value::as_str)
            && let Some(turn_id) = request.get("turnId").and_then(Value::as_str)
            && let Some(pending) = st.pending_turns.get_mut(session).and_then(|turns| {
                turns.iter_mut().rev().find(|turn| {
                    turn.turn_id == turn_id
                        && turn.epoch == epoch
                        && turn.generation == request.get("wakeGeneration").and_then(Value::as_u64)
                        && request
                            .get("id")
                            .is_none_or(|id| turn.request.get("id") == Some(id))
                })
            })
        {
            pending.reply = reply.clone();
            pending.notification = Some(state::PendingNotification {
                title: title.clone(),
                text: text.clone(),
                moment: moment.into(),
                harness,
            });
        }
        persist(dir, st, request, reply, adopted)?;
        let sent = harness || send(&title, &text);
        audit(dir, moment, sent);
        Ok(())
    }
}

pub(super) fn deliver_pending(dir: &Path, note: &state::PendingNotification) {
    let sent = note.harness || send(&note.title, &note.text);
    audit(dir, &note.moment, sent);
}

fn audit(dir: &Path, moment: &str, sent: bool) {
    // Delivery and its audit entry are best effort once the operation is durable.
    let _ = state::append_log(
        dir,
        &json!({"ts":now_millis(),"event":"notified","moment":moment,"sent":sent}),
    );
}

fn notification_subject(source: &str) -> String {
    // A title may itself quote code or include paths. Leave those out of desktop text.
    let mut prose = String::new();
    let scrubbed = scrub_title(source);
    let mut chars = scrubbed.chars().peekable();
    let mut code = None;
    while let Some(ch) = chars.next() {
        if ch == '`' {
            let mut fence = 1;
            while chars.next_if_eq(&'`').is_some() {
                fence += 1;
            }
            if code.is_none() {
                code = Some(fence);
                prose.push(' ');
            } else if code == Some(fence) {
                code = None;
            }
        } else if code.is_none() {
            prose.push(ch);
        }
    }
    let plain: String = title_chars(&prose).collect();
    let words: Vec<_> = plain
        .split_whitespace()
        .filter(|word| !word.contains(['/', '\\']))
        .collect();
    scrub_title(&words.join(" "))
}

fn send(title: &str, text: &str) -> bool {
    let mut command =
        if let Some(program) = std::env::var_os("ADLC_NEXT_NOTIFIER").filter(|p| !p.is_empty()) {
            Command::new(program)
        } else if cfg!(target_os = "macos") {
            let mut command = Command::new("/usr/bin/osascript");
            command.args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
            ]);
            command
        } else {
            return false;
        };
    let deadline = Instant::now() + NOTIFIER_LIMIT;
    let Ok(mut child) = command
        .args([title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    std::thread::sleep(remaining.min(Duration::from_millis(20)));
                    continue;
                }
            }
            Err(_) => {}
        }
        let _ = child.kill();
        // Reap the child without extending the reply's deadline.
        let _ = std::thread::Builder::new().spawn(move || child.wait());
        return false;
    }
}

/// How long a notification program may run before it is killed and the step goes on.
const NOTIFIER_LIMIT: Duration = Duration::from_secs(5);

#[cfg(test)]
mod limit_tests {
    // The lifecycle tests check that finish waits at least this long for a hanging program and
    // returns long before it ends; this pins the limit itself.
    #[test]
    fn a_notification_program_gets_five_seconds() {
        assert_eq!(super::NOTIFIER_LIMIT, std::time::Duration::from_secs(5));
    }
}
