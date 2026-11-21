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
            .existing_work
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
            .join(&st.run)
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
        let harness = st.capabilities.get("notifications") == Some(&true);
        if harness {
            reply["notification"] = json!({"title":title,"text":text});
        }
        persist(dir, st, request, reply, adopted)?;
        let sent = harness || send(&title, &text);
        // Delivery and its audit entry are best effort once the operation is durable.
        let _ = state::append_log(
            dir,
            &json!({"ts":now_millis(),"event":"notified","moment":moment,"sent":sent}),
        );
        Ok(())
    }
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
    let deadline = Instant::now() + Duration::from_secs(5);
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
