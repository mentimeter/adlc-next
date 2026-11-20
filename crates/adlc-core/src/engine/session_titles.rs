use super::{Engine, Repo, RunState, RunStatus, Settings, WaitingFor, state};
use crate::session_title::{End, root_title};
use adlc_evidence::{
    StepResult, Verify, check_chain, closing, has_signature, local_commit_refs,
    with_git_read_deadline,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CERTIFICATE_BUDGET: Duration = Duration::from_secs(2);
const PR_RECORD_LIMIT: u64 = 16 * 1024;
const MEMO_LIMIT: usize = 32;

#[derive(PartialEq, Eq)]
struct Snapshot {
    repository: PathBuf,
    run: String,
    certificate: String,
    head: String,
    pull: Option<Vec<u8>>,
}

/// Cache recent verified snapshots. Never hold the lock across Git reads.
#[derive(Default)]
pub(super) struct CertificateMemo(Mutex<VecDeque<(Snapshot, bool)>>);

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
        let path = state::run_dir(&repo.common_dir, &st.run).join("pull-request.json");
        let unreadable = || {
            st.pull_request_held
                .then_some(End::Hold { certified: false })
        };
        let Ok(bytes) = read_pull(&path) else {
            return unreadable();
        };
        let Ok(pull) = bytes
            .as_deref()
            .map(serde_json::from_slice::<Value>)
            .transpose()
        else {
            return unreadable();
        };
        let pull = pull.unwrap_or_default();
        let number = pull["number"].as_u64();
        if number.is_none() && !st.pull_request_held {
            return None;
        }
        let certified = !st.eval
            && with_git_read_deadline(Instant::now() + CERTIFICATE_BUDGET, || {
                self.certified(repo, st, bytes, &pull, number.is_some())
                    .unwrap_or(false)
            });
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
        pull: &Value,
        numbered: bool,
    ) -> Option<bool> {
        let cert_ref = format!("refs/adlc/cert/{}", st.run);
        let head_ref = format!("refs/heads/{}", st.branch.as_deref()?);
        let names = [cert_ref.as_str(), head_ref.as_str()];
        let mut refs = local_commit_refs(&repo.top, &names).ok()?;
        let key = Snapshot {
            repository: repo.common_dir.clone(),
            run: st.run.clone(),
            certificate: refs.remove(&cert_ref)?,
            head: refs.remove(&head_ref)?,
            pull: bytes,
        };
        if let Some((_, certified)) = self.0.lock().ok()?.iter().find(|(saved, _)| *saved == key) {
            return Some(*certified);
        }
        let chain = check_chain(&repo.top, &st.run, &Verify::Unsigned).ok()?;
        // Ref changes during a check must not be cached against the old snapshot.
        if chain.commits.last()? != &key.certificate {
            return None;
        }
        let tip = chain.tip?;
        let mut certified = !tip.predicate.eval
            && closing(&tip.predicate.step)
            && tip.predicate.result == StepResult::Pass
            && tip.subject.first()?.digest.git_commit == key.head
            && (!numbered || pull["headSha"].as_str() == Some(&key.head));
        if certified {
            for commit in &chain.commits {
                if !has_signature(&repo.top, commit).ok()? {
                    certified = false;
                    break;
                }
            }
        }
        if certified {
            let current = local_commit_refs(&repo.top, &names).ok()?;
            if current.get(&cert_ref) != Some(&key.certificate)
                || current.get(&head_ref) != Some(&key.head)
            {
                return None;
            }
        }
        let mut memo = self.0.lock().ok()?;
        if memo.len() == MEMO_LIMIT {
            memo.pop_front();
        }
        memo.push_back((key, certified));
        Some(certified)
    }
}

fn read_pull(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() && metadata.len() <= PR_RECORD_LIMIT => metadata,
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    std::fs::File::open(path)?
        .take(PR_RECORD_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > PR_RECORD_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}
