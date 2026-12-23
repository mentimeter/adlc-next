//! Team review is a prerequisite to person approval, not signing evidence.
use crate::{
    approve,
    engine::now_millis,
    git::Repo,
    planning, publication,
    pull_request_step::{
        GitHubPullRequests, PlanPull, PullRequests, team_host_error as host_error,
    },
    refusal::Refusal,
    settings::{PlanReview, Settings},
    state::{self, RunState},
};
use adlc_ticket::approval::Covered;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const FILE: &str = "plan-review.json";
const SCHEMA: &str = "adlc.plan-review/1";
const INTERRUPTED: &str = "Opening team review was interrupted; check GitHub for a partial result.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Waiting,
    Approved,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    schema: String,
    digest: String,
    commit: Option<String>,
    number: Option<u64>,
    url: Option<String>,
    reviewers: Vec<String>,
    state: State,
    opened_at: Option<u64>,
    checked_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approved_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) draft: Option<PlanPull>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    opening: bool,
}

impl Review {
    fn new(digest: String, reviewers: Vec<String>, previous: Option<&Self>) -> Self {
        Self {
            schema: SCHEMA.into(),
            digest,
            commit: None,
            number: None,
            url: None,
            reviewers,
            state: State::Waiting,
            opened_at: None,
            checked_at: None,
            approved_by: None,
            error: None,
            author: None,
            repository: previous.and_then(|old| old.repository.clone()),
            previous_number: previous.and_then(|old| old.number.or(old.previous_number)),
            draft: previous.and_then(|old| old.draft.clone()),
            opening: false,
        }
    }

    pub(crate) fn open_for(&self, st: &RunState) -> bool {
        st.questions.iter().any(|q| self.matches_question(&q.id))
    }

    pub(crate) fn matches_question(&self, id: &str) -> bool {
        id.strip_prefix("approval-")
            .is_some_and(|id| self.digest.get(7..19) == Some(id))
    }

    /// The number and URL of the pull request that team review opened or commented on.
    pub(crate) fn pull(&self) -> Option<(u64, String)> {
        Some((self.number?, self.url.clone()?))
    }

    pub(crate) fn blocks_approval(&self) -> bool {
        matches!(self.state, State::Waiting | State::Failed)
    }

    pub(crate) fn packet(&self) -> Value {
        let mut packet = json!({
            "state": self.state, "number": self.number, "url": self.url,
            "commit": self.commit, "reviewers": self.reviewers,
        });
        if let Some(name) = &self.approved_by {
            packet["approvedBy"] = json!(name);
        }
        if let Some(error) = &self.error {
            packet["error"] = json!(error);
        }
        packet
    }

    pub(crate) fn refusal(&self) -> Refusal {
        let detail = self
            .error
            .as_ref()
            .map_or_else(String::new, |e| format!(" {e}"));
        let message = match (&self.url, self.state) {
            (Some(url), State::Failed) => format!("Team review could not open at {url}.{detail}"),
            (Some(url), _) => format!(
                "Team review is pending at {url}. Ask the reviewers to review the plan there.{detail}"
            ),
            (None, _) => format!("Team review is not open on GitHub.{detail}"),
        };
        let next = if self.state == State::Failed {
            "Call next to see the recorded failure again. To continue without team review, the owner says so in this chat: request the `confirm` action with kind `skip-team-review`, then relay their go-ahead. Under Claude Code, which has no `confirm` action, the owner runs adlc-next approve --without-team-review in a terminal."
        } else {
            "Call next to check again. To continue without team review, the owner says so in this chat: request the `confirm` action with kind `skip-team-review`, then relay their go-ahead. Under Claude Code, which has no `confirm` action, the owner runs adlc-next approve --without-team-review in a terminal."
        };
        Refusal::new("team-review-pending", message, next)
    }

    pub(crate) fn footer(&self) -> Option<String> {
        match (&self.error, self.state, self.number, self.opened_at) {
            (Some(error), State::Waiting | State::Failed, _, _) => {
                Some(format!("Team review: {error}"))
            }
            (_, State::Waiting, Some(number), Some(at)) => Some(format!(
                "Team review: waiting on #{number} since {}",
                adlc_evidence::timestamp_at(at / 1000)
            )),
            _ => None,
        }
    }

    fn log(&self, dir: &Path, event: &str) -> Result<(), Refusal> {
        let mut entry = json!({
            "ts":now_millis(), "event":event, "digest":self.digest, "commit":self.commit,
            "number":self.number,
        });
        if let Some(name) = &self.approved_by {
            entry["approvedBy"] = json!(name);
        }
        if let Some(error) = &self.error {
            entry["error"] = json!(error);
        }
        state::append_log(dir, &entry).map_err(state_error)
    }
}

fn state_error(error: std::io::Error) -> Refusal {
    Refusal::new(
        "state-io",
        format!("Cannot read or save {FILE}: {error}."),
        "Restore the run's team review state and make the run folder writable, then call next.",
    )
}

fn read(dir: &Path) -> Result<Option<Review>, Refusal> {
    let bytes = match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(state_error(e)),
    };
    let review: Review = serde_json::from_slice(&bytes).map_err(|e| state_error(e.into()))?;
    if review.schema != SCHEMA {
        return Err(state_error(std::io::Error::other(
            "unsupported team review schema",
        )));
    }
    Ok(Some(review))
}

pub(crate) fn stored(dir: &Path) -> Option<Review> {
    read(dir).ok().flatten()
}

fn config(repo: &Repo, st: &RunState) -> Result<PlanReview, Refusal> {
    Settings::load_for_run(st.eval)
        .unwrap_or_default()
        .with_run(&st.overrides)
        .team_review(repo, st)
}

pub(crate) fn applies(repo: &Repo, st: &RunState, covered: &Covered) -> Result<bool, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if st.eval {
        return Ok(false);
    }
    match read(&dir)? {
        Some(review) => Ok(review.digest == covered.hash() || config(repo, st)?.team),
        None => Ok(config(repo, st).is_ok_and(|cfg| cfg.team)),
    }
}

/// The caller holds the run lock. Host errors are durable state, not engine refusals.
pub(crate) fn refresh(
    repo: &Repo,
    st: &RunState,
    covered: &Covered,
    skip: bool,
    before_host: impl FnOnce(),
) -> Result<Option<Review>, Refusal> {
    if st.eval {
        return Ok(None);
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let previous = read(&dir)?;
    let digest = covered.hash();
    let mut review = match &previous {
        Some(old) if old.digest == digest => old.clone(),
        _ => {
            let cfg = match config(repo, st) {
                Err(_) if previous.is_none() => return Ok(None),
                result => result?,
            };
            if !cfg.team {
                return Ok(None);
            }
            Review::new(digest, cfg.reviewers, previous.as_ref())
        }
    };
    if review.state == State::Skipped || (!skip && review.state == State::Failed) {
        return Ok(Some(review));
    }
    if skip {
        review.state = State::Skipped;
        review.error = None;
        review.approved_by = None;
        review.opening = false;
        state::save_json_atomic(&dir, FILE, &review).map_err(state_error)?;
        review.log(&dir, "plan-review-skipped")?;
        return Ok(Some(review));
    }
    if review.opening {
        review.opening = false;
        review.state = State::Failed;
        review.error = Some(INTERRUPTED.into());
        state::save_json_atomic(&dir, FILE, &review).map_err(state_error)?;
        review.log(&dir, "plan-review-failed")?;
        return Ok(Some(review));
    }
    if review.opened_at.is_none() {
        let head = crate::statements::head(repo);
        review.commit = head.as_ref().ok().cloned();
        let result = match head {
            Err(e) => Err(e),
            Ok(_) if repo.branch.is_none() => {
                Err(host_error("HEAD is detached; team review needs a branch."))
            }
            Ok(head)
                if committed_plan(repo, st, &head)
                    .is_none_or(|plan| plan.hash() != review.digest) =>
            {
                review.commit = None;
                let prefix = format!(".adlc/changes/{}", st.folder());
                let paths = crate::statements::dirty_under(repo, "plan-approval", &prefix)
                    .map(|(_, hidden, changed)| [hidden, changed].concat())
                    .unwrap_or_default();
                review.error = Some(format!(
                    "Commit the covered plan before opening team review. {}",
                    planning::approval_commit_next(st.folder(), &dir, &paths)
                ));
                Ok(())
            }
            Ok(head) => {
                // If the process dies during a remote write, do not post it again.
                review.opening = true;
                state::save_json_atomic(&dir, FILE, &review).map_err(state_error)?;
                before_host();
                review.opening = false;
                open(repo, st, covered, &head, &mut review)
            }
        };
        if let Err(e) = result {
            review.state = State::Failed;
            review.error = Some(safe_error(&e.message));
        }
        state::save_json_atomic(&dir, FILE, &review).map_err(state_error)?;
        if review.opened_at.is_some() {
            review.log(&dir, "plan-review-opened")?;
        }
        if review.state == State::Failed {
            review.log(&dir, "plan-review-failed")?;
        }
    } else {
        before_host();
        let old_approval = review.approved_by.take();
        let old_error = review.error.take();
        review.checked_at = Some(now_millis());
        match approved_by(repo, &review) {
            Ok(name) => review.approved_by = name,
            Err(e) => review.error = Some(safe_error(&e.message)),
        }
        review.state = if review.approved_by.is_some() {
            State::Approved
        } else {
            State::Waiting
        };
        state::save_json_atomic(&dir, FILE, &review).map_err(state_error)?;
        if review.approved_by.is_some() && old_approval != review.approved_by {
            review.log(&dir, "plan-review-approved")?;
        }
        if review.error.is_some() && old_error != review.error {
            review.log(&dir, "plan-review-failed")?;
        }
    }
    Ok(Some(review))
}

fn safe_error(message: &str) -> String {
    let known: Vec<_> = ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .filter(|s| !s.is_empty())
        .collect();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    adlc_evidence::scrub(message, &known)
}

fn committed_plan(repo: &Repo, st: &RunState, head: &str) -> Option<Covered> {
    let show = |name: &str| {
        let out = adlc_evidence::git_output(
            adlc_evidence::git_read_command(&repo.top).ok()?.args([
                "show",
                &format!("{head}:.adlc/changes/{}/{name}", st.folder()),
            ]),
            &[],
        )
        .ok()?;
        out.status.success().then_some(out.stdout)
    };
    let spec = adlc_ticket::spec::parse(std::str::from_utf8(&show("spec.md")?).ok()?).ok()?;
    let ticket: Value = serde_json::from_slice(&show("ticket.json")?).ok()?;
    Some(adlc_ticket::approval::covered_ticket(&spec, &ticket))
}

fn open(
    repo: &Repo,
    st: &RunState,
    covered: &Covered,
    head: &str,
    review: &mut Review,
) -> Result<(), Refusal> {
    let host = GitHubPullRequests::for_team_review(&repo.top)?;
    let base = publication::publish_plan(repo, st, head)?;
    let branch = st
        .branch
        .as_deref()
        .expect("publication verified the branch");
    let ask = if review.reviewers.is_empty() {
        "Please read the plan and review this commit before the owner approves it.".into()
    } else {
        let mentions = review
            .reviewers
            .iter()
            .map(|name| format!("@{name}"))
            .collect::<Vec<_>>();
        format!(
            "{}, please read the plan and review this commit before the owner approves it.",
            mentions.join(", ")
        )
    };
    let body = format!(
        "{}\n\n{ask}\n\nPlan digest: `{}`\nPlan commit: `{head}`",
        approve::prompt_body(covered),
        review.digest
    );
    let previous = review
        .repository
        .as_ref()
        .filter(|name| name.eq_ignore_ascii_case(host.repository()))
        .and(review.previous_number);
    let existing = host.find_plan_pull(branch, previous)?;
    let (pull, needs_comment) = if let Some(pull) = existing {
        if review
            .draft
            .as_ref()
            .is_some_and(|draft| draft.url != pull.url)
        {
            review.draft = None;
        }
        (pull, true)
    } else {
        let title = planning::pull_request_title(&repo.top, &st.run)
            .or_else(|| planning::plan_title(&repo.top, &st.run))
            .unwrap_or_else(|| "Plan review".into());
        let pull = host.create_plan_draft(branch, &base, &title, &body)?;
        review.draft = Some(pull.clone());
        (pull, false)
    };
    review.number = Some(pull.number);
    review.url = Some(pull.url);
    review.author = Some(pull.author);
    review.repository = Some(host.repository().into());
    review.previous_number = None;
    if needs_comment {
        host.post_plan_comment(pull.number, &body)?;
    }
    host.request_plan_reviewers(pull.number, &review.reviewers)?;
    // The run report shows the plan on the draft too, best effort (contract §6,
    // "`pull-request`: artifacts"). It never fails team review.
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let personal = Settings::load_for_run(st.eval)
        .ok()
        .and_then(|settings| settings.pull_request_artifacts);
    let level = crate::pull_request_step::artifacts::level(&repo.top, &dir, personal, st.eval)
        .unwrap_or_default();
    if level != crate::settings::ArtifactsLevel::Off
        && let Some(url) = review.url.clone()
    {
        crate::pull_request_step::artifacts::publish_run_report(
            &repo.top,
            &dir,
            &st.run,
            level,
            &host,
            (pull.number, &url),
            head,
        );
    }
    review.opened_at = Some(now_millis());
    review.error = None;
    Ok(())
}

fn approved_by(repo: &Repo, review: &Review) -> Result<Option<String>, Refusal> {
    let host = GitHubPullRequests::for_team_review(&repo.top)?;
    let (Some(number), Some(author), Some(commit), Some(repository)) = (
        review.number,
        &review.author,
        &review.commit,
        &review.repository,
    ) else {
        return Err(host_error(
            "The stored team review has no pull request or plan commit.",
        ));
    };
    if !repository.eq_ignore_ascii_case(host.repository()) {
        return Err(host_error(
            "GitHub no longer points at the repository that opened team review.",
        ));
    }
    let token_user = host.team_login()?;
    let mut latest = BTreeMap::<String, Value>::new();
    for page in 1..=3 {
        let reviews = host.review_page(number, page)?;
        let last_page = reviews.len() < 100;
        for entry in reviews {
            let login = entry["login"].as_str().unwrap_or_default();
            if login.is_empty()
                || entry["userType"] != "User"
                || login.eq_ignore_ascii_case(author)
                || login.eq_ignore_ascii_case(&token_user)
                || entry["commit"] != *commit
                || !matches!(
                    entry["state"].as_str(),
                    Some("APPROVED" | "CHANGES_REQUESTED" | "DISMISSED")
                )
                || (!review.reviewers.is_empty()
                    && !review
                        .reviewers
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(login)))
                // Without named reviewers, only a person with a role in the repository counts,
                // never any GitHub user who can comment on a public pull request.
                || (review.reviewers.is_empty() && !crate::named_issue::inside_association(entry["association"].as_str()))
            {
                continue;
            }
            let stamp = |value: &Value| {
                (
                    value["submittedAt"].as_str().unwrap_or_default().to_owned(),
                    value["id"].as_u64().unwrap_or_default(),
                )
            };
            let slot = latest.entry(login.to_ascii_lowercase()).or_default();
            if stamp(&entry) > stamp(slot) {
                *slot = entry;
            }
        }
        if last_page {
            return Ok(latest
                .values()
                .find(|entry| entry["state"] == "APPROVED")
                .and_then(|entry| entry["login"].as_str())
                .map(str::to_owned));
        }
    }
    Err(host_error(
        "GitHub returned too many reviews to check the latest decision.",
    ))
}
