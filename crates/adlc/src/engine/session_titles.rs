use super::{Engine, Refusal, Repo, RunState, RunStatus, Settings, WaitingFor, state};
use crate::session_title::{End, Open, Wait, title_tokens};
use adlc_evidence::local_commit_ref;
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const TITLE_BUDGET: Duration = Duration::from_secs(2);

fn title_budget() -> Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration("session-title", TITLE_BUDGET)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        TITLE_BUDGET
    }
}
const RECORD_LIMIT: u64 = 64 * 1024;
const MEMO_LIMIT: usize = 32;

#[derive(PartialEq, Eq)]
struct Snapshot {
    repository: PathBuf,
    run: String,
    subject: String,
    head: String,
    pull: Option<Vec<u8>>,
}

/// Cache recent close/tip comparisons. Never hold the cache lock across I/O.
#[derive(Default)]
pub(super) struct CertificateMemo {
    cache: Mutex<VecDeque<(Snapshot, bool)>>,
    // At most one outstanding record reader, even if storage stops responding.
    reader: Arc<Mutex<()>>,
}

impl Engine {
    pub(super) fn add_session_title(
        &self,
        reply: &mut Value,
        st: &RunState,
        repo: &Repo,
        session: &str,
        loaded: Option<&Result<Settings, Refusal>>,
    ) {
        if st.root_session.as_deref() != Some(session) {
            return;
        }
        if let Some(loaded) = loaded {
            if let Ok(settings) = loaded {
                self.add_session_title_with_settings(reply, st, repo, session, settings);
            }
            return;
        }
        // A finished run still uses the person's title rule.
        let settings = if st.eval {
            Ok(Settings::default())
        } else {
            Settings::load()
        };
        if let Ok(settings) = settings {
            self.add_session_title_with_settings(reply, st, repo, session, &settings);
        }
    }

    /// The title of a `status` reply while a `done` runs: the phase, then `check`, the words
    /// of the running check (contract §7.2, "`status`: a running check").
    pub(super) fn add_checking_title(
        &self,
        reply: &mut Value,
        st: &RunState,
        repo: &Repo,
        session: &str,
        check: &str,
    ) {
        let Some(root) = st.root_session.as_deref() else {
            return;
        };
        // A child of the run, such as a builder that runs done, names the root's title with
        // `titleSession`. A run that waits for a person keeps its waiting title.
        let child = root != session;
        let member = st.builder.as_deref() == Some(session)
            || st.sessions.contains(session)
            || st.has_recorded_ancestor(&repo.common_dir, session);
        if child && (!member || st.waiting_for != WaitingFor::Agent) {
            return;
        }
        let settings = if st.eval {
            Ok(Settings::default())
        } else {
            Settings::load()
        };
        if let Ok(settings) = settings {
            self.title_with(reply, st, repo, root, &settings, Some(check));
            if child && reply.get("sessionTitle").is_some() {
                reply["titleSession"] = json!(root);
                reply.as_object_mut().map(|reply| reply.remove("taskName"));
            }
        }
    }

    pub(super) fn add_session_title_with_settings(
        &self,
        reply: &mut Value,
        st: &RunState,
        repo: &Repo,
        session: &str,
        settings: &Settings,
    ) {
        self.title_with(reply, st, repo, session, settings, None);
    }

    fn title_with(
        &self,
        reply: &mut Value,
        st: &RunState,
        repo: &Repo,
        session: &str,
        settings: &Settings,
        check: Option<&str>,
    ) {
        if st.root_session.as_deref() != Some(session)
            || (st.status == RunStatus::Stopped
                && st
                    .stopped
                    .as_ref()
                    .is_some_and(|stop| stop["policy"] == "undo"))
        {
            return;
        }
        let deadline = adlc_base::clock::now() + title_budget();
        // The ticket is read at most once, for the title and the task name.
        let ticket = OnceCell::new();
        let read_ticket = || -> io::Result<Option<String>> {
            match ticket.get_or_init(|| {
                self.title_certificates
                    .ticket_title(repo, st, deadline)
                    .map_err(|error| error.kind())
            }) {
                Ok(title) => Ok(title.clone()),
                Err(kind) => Err((*kind).into()),
            }
        };
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let step = self.open_step(st, repo).map(|step| step.id);
        let wait = match (st.status, st.waiting_for) {
            (RunStatus::Open, WaitingFor::Owner) => Some(match step {
                Some("plan-approval")
                    if crate::team_review::stored(&dir)
                        .is_some_and(|review| review.open_for(st) && review.blocks_approval()) =>
                {
                    Wait::TeamReview
                }
                Some("plan-approval") => Wait::Approval,
                _ => Wait::Answer,
            }),
            (RunStatus::Open, WaitingFor::Engineer) => Some(Wait::Engineer),
            _ => None,
        };
        let open = Open {
            step,
            wait,
            round: crate::reopen::round_number(&dir, st.open),
            check: check.filter(|_| wait.is_none()),
            joined: step == Some("test-first") && crate::build_steps::joined(&dir, &self.table),
        };
        let end = match st.status {
            RunStatus::Stopped => Some(End::Stopped),
            RunStatus::Finished => self.title_certificates.finished(repo, st, deadline),
            RunStatus::Open => None,
        };
        let pull = self.title_certificates.pull_number(repo, st, deadline);
        let tokens = title_tokens(open, end, pull);
        let label = settings.session_title(&st.request, &repo.top, &st.run, read_ticket, &tokens);
        let task = (!st.eval
            && crate::worktree::Host::detect() == crate::worktree::Host::OpenChamber
            && repo.top.join(".git").is_file())
        .then(|| settings.task_name(&st.request, &repo.top, &st.run, read_ticket, &tokens))
        .flatten();
        if let Some(task) = task {
            reply["taskName"] = json!(task);
        }
        if let Some(title) = label {
            reply["sessionTitle"] = json!(title);
        }
    }
}

impl CertificateMemo {
    fn ticket_title(
        &self,
        repo: &Repo,
        st: &RunState,
        deadline: Instant,
    ) -> io::Result<Option<String>> {
        let path = repo
            .top
            .join(".adlc/changes")
            .join(st.folder())
            .join("ticket.json");
        // The run folder, changes, and .adlc must also be real directories.
        let Some(bytes) = self.read_record(path, deadline, 3)? else {
            return Ok(None);
        };
        let ticket = adlc_ticket::ticket::from_bytes(&bytes, &st.run)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        Ok(ticket["title"].as_str().map(str::to_owned))
    }

    /// The number of the run's pull request, once the `pull-request` step recorded it.
    fn pull_number(&self, repo: &Repo, st: &RunState, deadline: Instant) -> Option<u64> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let bytes = self
            .read_record(dir.join("pull-request.json"), deadline, 0)
            .ok()??;
        serde_json::from_slice::<Value>(&bytes).ok()?["number"].as_u64()
    }

    fn finished(&self, repo: &Repo, st: &RunState, deadline: Instant) -> Option<End> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let Ok(bytes) = self.read_record(dir.join("pull-request.json"), deadline, 0) else {
            return Some(End::Uncertified);
        };
        let Ok(pull) = bytes
            .as_deref()
            .map(serde_json::from_slice::<Value>)
            .transpose()
        else {
            return Some(End::Uncertified);
        };
        let pull = pull.unwrap_or_default();
        let number = pull["number"].as_u64();
        if number.is_none() {
            if bytes.is_some() {
                return Some(End::Uncertified);
            }
            if !st.pull_request_held {
                return None;
            }
        }
        let certified = !st.eval && self.certified(repo, st, bytes, deadline).unwrap_or(false);
        Some(match number {
            Some(number) => End::PullRequest { number, certified },
            None => End::Hold { certified },
        })
    }

    fn certified(
        &self,
        repo: &Repo,
        st: &RunState,
        bytes: Option<Vec<u8>>,
        deadline: Instant,
    ) -> Option<bool> {
        let Some(state::CloseResult::Pass { branch, subject }) = &st.close else {
            return Some(false);
        };
        if st.branch.as_ref() != Some(branch) {
            return Some(false);
        }
        let head =
            local_commit_ref(&repo.top, &format!("refs/heads/{branch}"), deadline).ok()??;
        if adlc_base::clock::now() >= deadline {
            return None;
        }
        let key = Snapshot {
            repository: repo.common_dir.clone(),
            run: st.run.clone(),
            subject: subject.clone(),
            head,
            pull: bytes,
        };
        let mut memo = self.cache.lock().ok()?;
        if let Some((_, certified)) = memo.iter().find(|(saved, _)| *saved == key) {
            return Some(*certified);
        }
        let certified = key.subject == key.head;
        if memo.len() == MEMO_LIMIT {
            memo.pop_front();
        }
        memo.push_back((key, certified));
        Some(certified)
    }

    fn read_record(
        &self,
        path: PathBuf,
        deadline: Instant,
        parent_checks: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        let timeout = || io::Error::from(io::ErrorKind::TimedOut);
        if adlc_base::clock::now() >= deadline {
            return Err(timeout());
        }
        // Regular files can stall on storage despite a nonblocking open.
        let reader = Arc::clone(&self.reader);
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new().spawn(move || {
            let result = reader
                .try_lock()
                .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))
                .and_then(|_guard| read_regular_record(&path, parent_checks));
            let _ = send.send(result);
        })?;
        loop {
            let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
            if remaining.is_zero() {
                return Err(timeout());
            }
            match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(timeout()),
            }
        }
    }
}

fn read_regular_record(path: &Path, parent_checks: usize) -> io::Result<Option<Vec<u8>>> {
    let parents: Vec<_> = path.ancestors().skip(1).take(parent_checks).collect();
    for parent in parents.into_iter().rev() {
        match parent.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() && !link_like(&metadata) => {}
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    match path.symlink_metadata() {
        Ok(metadata) if safe_record(&metadata) => {}
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the reparse point itself; safe_record rejects its handle.
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !safe_record(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(RECORD_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > RECORD_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

fn safe_record(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file() && !link_like(metadata) && metadata.len() <= RECORD_LIMIT
}

fn link_like(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}
