use super::{Engine, Repo, RunState, RunStatus, Settings, WaitingFor, state};
use crate::session_title::{End, root_title};
use serde_json::{Value, json};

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
            RunStatus::Finished => finished(repo, st),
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

fn finished(repo: &Repo, st: &RunState) -> Option<End> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let pull: Option<Value> = std::fs::read(dir.join("pull-request.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let certificate: Option<adlc_evidence::Statement> =
        adlc_evidence::read_chain(&repo.top, &st.run)
            .ok()
            .and_then(|chain| serde_json::from_slice(&chain.last()?.1).ok())
            .filter(|statement: &adlc_evidence::Statement| {
                matches!(statement.predicate.step.as_str(), "certificate" | "minimal")
            });
    if let Some(pull) = pull
        && let Some(number) = pull["number"].as_u64()
    {
        let certified = certificate
            .and_then(|certificate| certificate.subject.into_iter().next())
            .is_some_and(|subject| pull["headSha"] == subject.digest.git_commit);
        Some(End::PullRequest { number, certified })
    } else {
        certificate.is_some().then_some(End::HoldCertified)
    }
}
