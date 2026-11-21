use super::{Engine, Repo, RunState, RunStatus, Settings, WaitingFor, state};
use crate::session_title::{End, root_title};
use adlc_evidence::local_commit_ref;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const CERTIFICATE_BUDGET: Duration = Duration::from_secs(2);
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
    ) {
        if st.root_session.as_deref() != Some(session) {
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

    pub(super) fn add_session_title_with_settings(
        &self,
        reply: &mut Value,
        st: &RunState,
        repo: &Repo,
        session: &str,
        settings: &Settings,
    ) {
        if st.root_session.as_deref() != Some(session) {
            return;
        }
        let Some(label) =
            settings.session_title(&st.request, &repo.top, &st.run, || ticket_title(repo, st))
        else {
            return;
        };
        let waiting = st.waiting_for == WaitingFor::Owner;
        let step = match self.open_step(st, repo).map(|step| step.id) {
            Some("plan-approval")
                if waiting
                    && crate::team_review::stored(&state::run_dir(&repo.common_dir, &st.run))
                        .is_some_and(|review| review.open_for(st) && review.blocks_approval()) =>
            {
                "team review"
            }
            Some("plan-approval") => "plan approval",
            Some(step) => step,
            None => "finished",
        };
        let end = match st.status {
            RunStatus::Stopped => Some(End::Stopped),
            RunStatus::Finished => self.title_certificates.finished(repo, st),
            RunStatus::Open => None,
        };
        reply["sessionTitle"] = json!(root_title(
            &label,
            step,
            waiting && st.status == RunStatus::Open,
            end
        ));
    }
}

fn ticket_title(repo: &Repo, st: &RunState) -> Option<String> {
    let dir = repo.top.join(".adlc/changes").join(&st.run);
    if dir
        .ancestors()
        .take(3)
        .any(|path| !path.symlink_metadata().is_ok_and(|meta| meta.is_dir()))
    {
        return None;
    }
    let path = dir.join("ticket.json");
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return None;
    }
    let ticket = adlc_ticket::ticket::load(&path, &st.run).ok()?;
    ticket["title"].as_str().map(str::to_owned)
}

impl CertificateMemo {
    fn finished(&self, repo: &Repo, st: &RunState) -> Option<End> {
        let deadline = Instant::now() + CERTIFICATE_BUDGET;
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let Ok(bytes) = self.read_record(dir.join("pull-request.json"), deadline) else {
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
        let certified = self
            .certified(repo, st, bytes, dir, deadline)
            .unwrap_or(false);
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
        dir: PathBuf,
        deadline: Instant,
    ) -> Option<bool> {
        let close = self
            .read_record(dir.join(state::CLOSE_RESULT_FILE), deadline)
            .ok()??;
        let state::CloseResult::Pass { branch, subject } = serde_json::from_slice(&close).ok()?
        else {
            return Some(false);
        };
        if st.branch.as_ref() != Some(&branch) {
            return Some(false);
        }
        let head =
            local_commit_ref(&repo.top, &format!("refs/heads/{branch}"), deadline).ok()??;
        if Instant::now() >= deadline {
            return None;
        }
        let key = Snapshot {
            repository: repo.common_dir.clone(),
            run: st.run.clone(),
            subject,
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

    fn read_record(&self, path: PathBuf, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
        let timeout = || io::Error::from(io::ErrorKind::TimedOut);
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        // Regular files can stall on storage despite a nonblocking open.
        let reader = Arc::clone(&self.reader);
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new().spawn(move || {
            let result = reader
                .try_lock()
                .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))
                .and_then(|_guard| read_regular_record(&path));
            let _ = send.send(result);
        })?;
        receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| timeout())?
    }
}

fn read_regular_record(path: &Path) -> io::Result<Option<Vec<u8>>> {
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
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return false;
        }
    }
    metadata.is_file() && metadata.len() <= RECORD_LIMIT
}
