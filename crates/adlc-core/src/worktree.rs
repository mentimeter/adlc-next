//! New work in its own worktree (contract 7.1, "New work in a worktree").
//!
//! The core decides whether a `/adlc-next <request>` is new work that should move. In OpenChamber,
//! the agent moves the session with OpenChamber's own worktree action, and the core only prepares
//! the checkout. Elsewhere the core creates or reuses a managed worktree, and the agent moves the
//! session there. The reply keeps a command that opens the harness there, for an agent that
//! cannot move a session.

use crate::harness_setup::Harness;
use crate::retroactive::{local, merged::Merged};
use crate::settings::WorktreeMode;
use crate::state::{self, RunStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The file in a worktree's own git folder that marks it as made by adlc-next.
pub const MARKER: &str = "adlc-next-worktree";
/// A handed-off worktree stays reserved this long while no run has started in it.
pub const HOLD: Duration = Duration::from_secs(12 * 60 * 60);
/// The longest wait for `git fetch` of origin's default branch.
pub const FETCH_LIMIT: Duration = Duration::from_secs(20);
/// A `start` param used when OpenChamber could not carry out a new-work move.
pub(crate) const MOVE_FAILED: &str = "worktreeMoveFailed";
/// What the text calls the worktree name that the agent chooses when the request gives no words.
const CHOSEN_NAME: &str = "<the worktree name you chose>";

mod carry;
pub mod choice;

pub use carry::carried;

/// Why a request runs where the session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Here {
    /// `worktree.mode` is `off`.
    Off,
    /// The folder is not in a git checkout.
    NoRepository,
    /// The session already works in a linked worktree.
    LinkedWorktree,
    /// HEAD is detached.
    Detached,
    /// The branch has an open run.
    OpenRun,
    /// There is no local ref of origin's default branch.
    NoOrigin,
    /// Eval mode never moves a run.
    Eval,
    /// Creating, reusing or filling the worktree failed. The text says why.
    Failed,
    /// The session already has the pull request branch at its verified head.
    ExistingPr,
}

/// What a hand-off moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// New work: a worktree at the latest origin default branch.
    New,
    /// The current branch: a worktree on that branch, with its uncommitted changes.
    ThisBranch,
}

/// The one question the core asks before it moves a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Choice {
    /// `worktree.mode` is `ask`: run here, or as new work in a worktree.
    HereOrNew,
    /// The request does not say whether it is for this branch or new work.
    BranchOrNew,
    /// The named pull request is closed but not merged.
    ClosedPr,
    /// The named pull request could not be read, with the core-owned reason.
    UnreadablePr(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOff {
    pub path: PathBuf,
    pub reused: bool,
    /// Origin's default branch for new work, or the carried branch.
    pub branch: String,
    /// The commit that the worktree has checked out.
    pub base: String,
    /// Set when the fetch of origin's default branch failed.
    pub notice: Option<String>,
    /// True when the worktree holds the session's branch and its uncommitted changes.
    pub carried: bool,
    /// For a fresh start from a merged branch: whether the tracking ref needs a fetch after moving.
    refresh_tracking: Option<bool>,
}

impl HandOff {
    /// The command that opens `harness` in the worktree, as [`open_command`] gives it.
    pub fn open_command(&self, request: &str, harness: Harness) -> Option<(String, bool)> {
        open_with_prompt(&self.path, &self.prompt(request), harness)
    }

    /// The first message of a session that opens in the worktree.
    fn prompt(&self, request: &str) -> String {
        match self.refresh_tracking {
            Some(refresh) => start_message(request, &fresh_start_setup(true, refresh)),
            None => adlc_next_prompt(request),
        }
    }
}

/// A move that OpenChamber makes: it creates the worktree and moves the session there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    /// Origin's default branch for new work, or the carried branch.
    pub branch: String,
    /// The commit that the new worktree starts from.
    pub base: String,
    /// Set when the fetch of origin's default branch failed.
    pub notice: Option<String>,
    /// For this branch: the changed files that OpenChamber carries. `None` for new work.
    pub carry: Option<Vec<String>>,
    /// For a fresh start from a merged branch: whether the tracking ref needs a fetch after moving.
    refresh_tracking: Option<bool>,
    /// For new work: the owner's `branch.prefix` as a name, such as `rafael`. `None` when the
    /// setting names a user that the core cannot read.
    branch_prefix: Option<String>,
}

impl Move {
    /// The prefix of the branch that new work gets after the move. `None` for this branch, and
    /// for new work whose prefix is unknown.
    fn new_prefix(&self) -> Option<&str> {
        self.branch_prefix
            .as_deref()
            .filter(|_| self.carry.is_none())
    }

    /// The name that the new worktree's branch gets after the move: the prefix and the
    /// worktree name, such as `rafael/add-csv-export`. `None` when there is no prefix or the
    /// request gives no words for the worktree name.
    pub fn new_branch(&self, request: &str) -> Option<String> {
        Some(crate::branch_prefix::branch_name(
            Some(self.new_prefix()?),
            &worktree_name(request)?,
        ))
    }

    /// The ref that the new branch starts from, for new work.
    pub fn start_ref(&self) -> Option<String> {
        self.carry.is_none().then(|| {
            if self.refresh_tracking == Some(true) {
                self.base.clone()
            } else {
                format!("origin/{}", self.branch)
            }
        })
    }

    /// The branch that the worktree checks out, for this branch.
    pub fn existing_branch(&self) -> Option<&str> {
        self.carry.is_some().then_some(self.branch.as_str())
    }
}

/// The harness that runs the core, as far as worktrees go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// OpenChamber creates worktrees and moves sessions with its own action.
    OpenChamber,
    /// Any other harness: the core creates the worktree.
    Other,
}

impl Host {
    /// OpenChamber sets `OPENCHAMBER_RUNTIME` for the OpenCode server that loads the adapter.
    pub fn detect() -> Self {
        if std::env::var_os("OPENCHAMBER_RUNTIME").is_some_and(|value| !value.is_empty()) {
            Self::OpenChamber
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Here(Here, Option<String>),
    HandOff(HandOff),
    Move(Move),
    /// A managed worktree on a pull request's existing branch.
    PrHandOff(HandOff),
    /// An OpenChamber move to a pull request's existing branch.
    PrMove(Move),
    Ask(Choice),
    Refuse(crate::refusal::Refusal),
}

/// The result of selecting a pull request before ordinary worktree routing.
#[derive(Debug, Clone, PartialEq)]
pub enum PrRoute {
    NoMatch,
    SameBranch(String),
    Decision(Decision),
    Refusal(crate::refusal::Refusal),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Marker {
    /// Seconds since the Unix epoch when the core last handed the worktree off.
    claimed: u64,
    /// The commit that the hand-off checked out.
    base: String,
    /// Set when the hand-off carried a branch and its changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carried: Option<Carried>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Carried {
    branch: String,
    request: String,
}

/// One worktree that adlc-next made.
#[derive(Debug, Clone)]
pub struct Managed {
    /// The worktree's own folder in the shared git folder.
    admin: PathBuf,
    pub path: PathBuf,
    marker: Option<Marker>,
}

/// The state that lets a request move.
struct Facts {
    repo: crate::git::Repo,
    branch: String,
    /// Origin's default branch, for example `main`.
    default: String,
}

fn facts(cwd: &Path) -> Result<Facts, Here> {
    let repo = crate::git::discover(cwd).map_err(|_| Here::NoRepository)?;
    // A linked worktree, or a submodule, has a `.git` file instead of a folder.
    if !repo.top.join(".git").is_dir() {
        return Err(Here::LinkedWorktree);
    }
    let branch = repo.branch.clone().ok_or(Here::Detached)?;
    let default = default_branch(&repo.top).ok_or(Here::NoOrigin)?;
    if state::find_run(&repo.common_dir, &branch).is_some_and(|run| run.status == RunStatus::Open) {
        return Err(Here::OpenRun);
    }
    Ok(Facts {
        repo,
        branch,
        default,
    })
}

/// Reads whether a request on a branch other than the default says what it is for. Only
/// complete, plain directions count. Anything else is unclear, and the core asks.
pub fn about(request: &str) -> Option<Work> {
    let text = request
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let text = text.strip_suffix('.').unwrap_or(&text);
    match text {
        "this branch"
        | "continue"
        | "continue this branch"
        | "continue on this branch"
        | "finish this"
        | "finish this branch"
        | "keep working on this branch" => return Some(Work::ThisBranch),
        "new work" => return Some(Work::New),
        _ => {}
    }
    use crate::retroactive::relation::{Relation, directive};
    match directive(request)? {
        Relation::Related => Some(Work::ThisBranch),
        Relation::Unrelated => Some(Work::New),
        Relation::Unclear => None,
    }
}

/// The checkout that holds an open run, as far as a separate request goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occupied<'a> {
    /// The branch that holds the open run.
    pub branch: &'a str,
    /// Origin's default branch, from its local ref. `None` when there is no such ref.
    pub default: Option<&'a str>,
}

impl<'a> Occupied<'a> {
    /// Reads `repo` for [`open_run_target`]. `default` is origin's default branch.
    pub(crate) fn of(repo: &'a crate::git::Repo, default: Option<&'a str>) -> Option<Self> {
        repo.branch
            .as_deref()
            .map(|branch| Self { branch, default })
    }
}

/// Whether `request` is separate work that moves to its own worktree from origin's default
/// branch instead of meeting the open run of `occupied` (contract §7.1, "A branch with an
/// open run"). This reads no file; the caller checks the session and the run.
pub fn open_run_target(
    occupied: &Occupied<'_>,
    mode: WorktreeMode,
    request: &str,
    open_request: &str,
) -> bool {
    let text = request.trim();
    let separate = occupied.default.is_some()
        && matches!(mode, WorktreeMode::Reuse | WorktreeMode::New)
        && !text.is_empty()
        && text != open_request.trim()
        && !crate::start_context::go_ahead(text)
        && crate::named_issue::pr::parse(text).is_none();
    // A direction for this branch is about the open run's work. Any other different request from
    // outside the run is separate work, on any branch and in any checkout.
    separate && about(text) != Some(Work::ThisBranch)
}

/// Decides where a new request runs and prepares the worktree for a hand-off.
pub fn decide(cwd: &Path, mode: WorktreeMode, request: &str, now: u64) -> Decision {
    decide_on(Host::Other, cwd, mode, request, now)
}

/// [`decide`] for `host`. In OpenChamber, the core creates no worktree.
pub fn decide_on(host: Host, cwd: &Path, mode: WorktreeMode, request: &str, now: u64) -> Decision {
    if let Ok(repo) = crate::git::discover(cwd) {
        match decide_pr_on(host, &repo, mode, request, now, false, "") {
            PrRoute::NoMatch => {}
            PrRoute::SameBranch(_) => return Decision::Here(Here::ExistingPr, None),
            PrRoute::Decision(decision) => return decision,
            PrRoute::Refusal(refusal) => return Decision::Refuse(refusal),
        }
    }
    if let Ok(repo) = crate::git::discover(cwd)
        && let Some(branch) = &repo.branch
        && !state::find_run(&repo.common_dir, branch)
            .is_some_and(|run| run.status == RunStatus::Open)
        && let Ok(work) = local::gather(&repo)
        && let Some(merged) =
            crate::retroactive::merged::merged(&repo, work["head"].as_str().unwrap())
    {
        return hand_off_merged(host, &repo, merged, mode, now);
    }
    if mode == WorktreeMode::Off {
        return Decision::Here(Here::Off, None);
    }
    let facts = match facts(cwd) {
        Ok(facts) => facts,
        Err(here) => return Decision::Here(here, None),
    };
    if mode == WorktreeMode::Ask {
        return Decision::Ask(Choice::HereOrNew);
    }
    let work = if facts.branch == facts.default {
        Work::New
    } else {
        match about(request) {
            Some(work) => work,
            None => return Decision::Ask(Choice::BranchOrNew),
        }
    };
    act(host, &facts, work, mode, request, now)
}

/// Select a whole-request PR link before applying ordinary new-work routing.
pub fn decide_pr_on(
    host: Host,
    repo: &crate::git::Repo,
    mode: WorktreeMode,
    request: &str,
    now: u64,
    move_failed: bool,
    session: &str,
) -> PrRoute {
    route_pr(
        host,
        repo,
        mode,
        request,
        now,
        session,
        PrAnswer::Initial { move_failed },
    )
}

#[derive(Clone, Copy)]
enum PrAnswer {
    Initial { move_failed: bool },
    Retry { allow_closed: bool },
}

/// Rechecks the PR after the owner answers a PR question.
pub(crate) fn answer_pr_on(
    host: Host,
    repo: &crate::git::Repo,
    mode: WorktreeMode,
    request: &str,
    now: u64,
    session: &str,
    allow_closed: bool,
) -> PrRoute {
    route_pr(
        host,
        repo,
        mode,
        request,
        now,
        session,
        PrAnswer::Retry { allow_closed },
    )
}

fn pr_refusal(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> PrRoute {
    PrRoute::Refusal(crate::refusal::Refusal::new(code, message, next))
}

fn route_pr(
    host: Host,
    repo: &crate::git::Repo,
    mode: WorktreeMode,
    request: &str,
    now: u64,
    session: &str,
    answer: PrAnswer,
) -> PrRoute {
    use crate::named_issue::pr::{self, OriginMatch, State};
    let Some(reference) = pr::parse(request) else {
        return PrRoute::NoMatch;
    };
    match reference.origin_match(&repo.top) {
        OriginMatch::Match => {}
        OriginMatch::Different => return PrRoute::NoMatch,
        OriginMatch::Unreadable => {
            let why = "cannot identify origin's GitHub repository; check the origin remote";
            return match answer {
                PrAnswer::Initial { move_failed: false } | PrAnswer::Retry { .. } => {
                    PrRoute::Decision(Decision::Ask(Choice::UnreadablePr(why.into())))
                }
                PrAnswer::Initial { move_failed: true } => pr_refusal(
                    "pull-request-unreadable",
                    why,
                    "Check the origin remote, then send the request again.",
                ),
            };
        }
    }
    let pull = match pr::read(&repo.top, &reference) {
        Ok(pull) => pull,
        Err(why) => {
            return match answer {
                PrAnswer::Initial { move_failed: false } | PrAnswer::Retry { .. } => {
                    PrRoute::Decision(Decision::Ask(Choice::UnreadablePr(why)))
                }
                PrAnswer::Initial { move_failed: true } => pr_refusal(
                    "pull-request-unreadable",
                    format!("Cannot read the pull request: {why}."),
                    "Check access to the pull request, then send the request again.",
                ),
            };
        }
    };
    if let Some(merged_at) = &pull.merged_at {
        return pr_refusal(
            "pull-request-merged",
            format!("The pull request was merged at {merged_at}."),
            "Describe any follow-up work in a separate request for new work.",
        );
    }
    if !pull.same_repository(&reference) {
        return pr_refusal(
            "pull-request-fork",
            "The pull request head is not in origin's repository.",
            "Fetch the fork's branch, create a local branch from it, and push that branch to origin. Open a pull request from it and send its link.",
        );
    }
    let head = pull.head_sha.to_ascii_lowercase();
    let branch = &pull.head_ref;
    let approved = choice::approved_pr(repo, session, request, branch, &head, now);
    let approved_now = matches!(answer, PrAnswer::Retry { allow_closed: true });
    if pull.state == State::Closed && !approved && !approved_now {
        return match answer {
            PrAnswer::Initial { move_failed: false } | PrAnswer::Retry { .. } => {
                PrRoute::Decision(Decision::Ask(Choice::ClosedPr))
            }
            PrAnswer::Initial { move_failed: true } => pr_refusal(
                "pull-request-closed",
                "The pull request is closed.",
                "Send the request again and choose whether to continue its branch.",
            ),
        };
    }
    let current_branch = read(&repo.top, &["symbolic-ref", "--short", "--quiet", "HEAD"]);
    if current_branch != repo.branch {
        return pr_refusal(
            "pull-request-branch-changed",
            "The checkout branch changed while the pull request was read.",
            "Check the current branch, then send the request again.",
        );
    }
    let same_branch = current_branch.as_deref() == Some(branch.as_str());
    if same_branch {
        if read(
            &repo.top,
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        )
        .as_deref()
            != Some(head.as_str())
        {
            return pr_refusal(
                "pull-request-head-mismatch",
                "The current branch does not match the pull request head.",
                "Check and protect any local changes or unpushed commits, then pull the branch first and send the request again.",
            );
        }
        if read(&repo.top, &["symbolic-ref", "--short", "--quiet", "HEAD"]).as_deref()
            != Some(branch.as_str())
        {
            return pr_refusal(
                "pull-request-branch-changed",
                "The checkout branch changed while the pull request was read.",
                "Check the current branch, then send the request again.",
            );
        }
        if approved_now
            && pull.state == State::Closed
            && let Err(refusal) =
                choice::approve_pr(repo, session, request, branch, &head, now, None)
        {
            return PrRoute::Refusal(refusal);
        }
        return PrRoute::SameBranch(head);
    }
    if matches!(answer, PrAnswer::Initial { move_failed: true }) {
        return pr_refusal(
            "pull-request-move-failed",
            "The session did not move to the pull request branch.",
            "Check the move failure, then send the pull request request again.",
        );
    }
    let decision = match prepare_pr(host, repo, mode, request, branch, &head, now) {
        Ok(decision) => decision,
        Err(why) => {
            return pr_refusal(
                "pull-request-worktree-failed",
                format!("Cannot prepare the pull request branch: {why}."),
                "Check the branch and worktrees, then send the request again.",
            );
        }
    };
    if approved_now && pull.state == State::Closed {
        let target = match &decision {
            Decision::PrHandOff(hand_off) => Some(hand_off.path.as_path()),
            _ => None,
        };
        if let Err(mut refusal) =
            choice::approve_pr(repo, session, request, branch, &head, now, target)
        {
            if let Some(path) = target {
                refusal.message = format!(
                    "{} The pull request branch {branch} was prepared in {}.",
                    refusal.message,
                    path.display()
                );
                refusal.next = format!(
                    "Fix the shared git storage, then open {} and send the pull request request again. Answer the closed pull request question if asked.",
                    path.display()
                );
            }
            return PrRoute::Refusal(refusal);
        }
    }
    PrRoute::Decision(decision)
}

/// Reads a local branch and the worktree currently holding it, if any.
fn local_pr_branch(
    repo: &crate::git::Repo,
    branch: &str,
) -> Result<Option<(String, String)>, String> {
    let reference = format!("refs/heads/{branch}");
    let text = read_text(
        &repo.top,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(objectname)%09%(worktreepath)",
            &reference,
        ],
    )
    .ok_or("cannot read local branches")?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let name = fields.next()?;
            let object = fields.next()?;
            let path = fields.next()?;
            (name == reference).then(|| (object.to_owned(), path.to_owned()))
        })
        .next())
}

fn prepare_pr(
    host: Host,
    repo: &crate::git::Repo,
    mode: WorktreeMode,
    request: &str,
    branch: &str,
    head: &str,
    now: u64,
) -> Result<Decision, String> {
    let _lock = lock(repo)?;
    fetch(&repo.top, branch).map_err(|why| format!("cannot fetch origin/{branch}: {why}"))?;
    let remote = format!("refs/remotes/origin/{branch}^{{commit}}");
    if read(&repo.top, &["rev-parse", "--verify", "--quiet", &remote]).as_deref() != Some(head) {
        return Err("origin's branch no longer matches the pull request head".into());
    }
    match local_pr_branch(repo, branch)? {
        Some((local, _)) if local != head => {
            return Err(format!(
                "local branch {branch} differs from the pull request head; it was not changed"
            ));
        }
        Some((_, path)) if !path.is_empty() => {
            return Err(format!("branch {branch} is already checked out at {path}"));
        }
        None => {
            run_git(
                &repo.top,
                &[
                    "branch",
                    "--track",
                    "--",
                    branch,
                    &format!("origin/{branch}"),
                ],
            )?;
        }
        _ => {}
    }
    match local_pr_branch(repo, branch)? {
        Some((local, path)) if local == head && path.is_empty() => {}
        _ => {
            return Err(format!(
                "branch {branch} changed while preparing the worktree"
            ));
        }
    }
    if host == Host::OpenChamber {
        return Ok(Decision::PrMove(Move {
            branch: branch.into(),
            base: head.into(),
            notice: None,
            carry: Some(Vec::new()),
            refresh_tracking: None,
            branch_prefix: None,
        }));
    }
    // Use a detached managed worktree first. Checking out an existing branch must never reset it.
    let mut target = None;
    if mode != WorktreeMode::New {
        for managed in list(&repo.common_dir) {
            if managed.path == repo.top || !idle(&managed, &repo.common_dir, now) {
                continue;
            }
            let old_head = read(
                &managed.path,
                &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
            );
            let old_branch = read(&managed.path, &["symbolic-ref", "--quiet", "HEAD"]);
            match run_git(
                &managed.path,
                &[
                    "checkout",
                    "--quiet",
                    "--no-overwrite-ignore",
                    "--detach",
                    head,
                ],
            ) {
                Ok(()) => {
                    if read(
                        &managed.path,
                        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
                    )
                    .as_deref()
                        != Some(head)
                        || read(&managed.path, &["symbolic-ref", "--quiet", "HEAD"]).is_some()
                    {
                        return Err(format!(
                            "the checkout at {} changed while preparing the worktree; check it before retrying",
                            managed.path.display()
                        ));
                    }
                    target = Some((managed.path, managed.admin, true));
                    break;
                }
                Err(why) => {
                    // An ignored file can block this checkout. Skip only if the checkout is
                    // still at its old ref and commit and remains idle.
                    if old_head
                        != read(
                            &managed.path,
                            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
                        )
                        || old_branch != read(&managed.path, &["symbolic-ref", "--quiet", "HEAD"])
                        || !idle(&managed, &repo.common_dir, now)
                    {
                        return Err(format!(
                            "could not prepare {} ({why}); check that worktree before retrying",
                            managed.path.display()
                        ));
                    }
                }
            }
        }
    }
    let (path, admin, reused) = match target {
        Some(target) => target,
        None => {
            let (path, admin) = add(repo, head)?;
            (path, admin, false)
        }
    };
    if read(&path, &["symbolic-ref", "--quiet", "HEAD"]).is_some()
        || read(
            &path,
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        )
        .as_deref()
            != Some(head)
    {
        return Err(format!(
            "the checkout at {} changed while preparing the worktree; check it before retrying",
            path.display()
        ));
    }
    if let Err(why) = run_git(
        &path,
        &["checkout", "--quiet", "--no-overwrite-ignore", branch, "--"],
    ) {
        return Err(format!(
            "could not check out {branch} at {} ({why}); check that worktree before retrying",
            path.display()
        ));
    }
    let expected_ref = format!("refs/heads/{branch}");
    if read(&path, &["symbolic-ref", "--quiet", "HEAD"]).as_deref() != Some(expected_ref.as_str())
        || read(
            &path,
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        )
        .as_deref()
            != Some(head)
    {
        return Err(format!(
            "the checkout at {} is no longer on branch {branch} at the pull request head; check that worktree before retrying",
            path.display()
        ));
    }
    if let Err(why) = claim(
        &admin,
        head,
        now,
        Some(Carried {
            branch: branch.into(),
            request: request.into(),
        }),
    ) {
        return Err(format!(
            "{why}; branch {branch} was prepared at {}, check that worktree before retrying",
            path.display()
        ));
    }
    Ok(Decision::PrHandOff(HandOff {
        path,
        reused,
        branch: branch.into(),
        base: head.into(),
        notice: None,
        carried: true,
        refresh_tracking: None,
    }))
}

/// True when `repo` is the main checkout on origin's default branch (`branch`).
pub(crate) fn is_default_branch_checkout(repo: &crate::git::Repo, branch: &str) -> bool {
    repo.top.join(".git").is_dir() && default_branch(&repo.top).as_deref() == Some(branch)
}

/// Hands off new work on origin's default branch (`branch`) when `mode` is `reuse` or `new`.
pub(crate) fn hand_off_default_branch(
    host: Host,
    repo: &crate::git::Repo,
    branch: &str,
    mode: WorktreeMode,
    now: u64,
) -> Decision {
    if !matches!(mode, WorktreeMode::Reuse | WorktreeMode::New) {
        return Decision::Here(Here::Off, None);
    }
    let failed = |why| Decision::Here(Here::Failed, Some(why));
    match host {
        Host::OpenChamber => new_move(repo, branch).map_or_else(failed, Decision::Move),
        Host::Other => new_work(repo, branch, mode, now).map_or_else(failed, Decision::HandOff),
    }
}

/// On a merged branch `off` and `ask` hand off as `reuse` does.
pub(crate) fn hand_off_merged(
    host: Host,
    repo: &crate::git::Repo,
    merged: Merged,
    mode: WorktreeMode,
    now: u64,
) -> Decision {
    let _lock = match lock(repo) {
        Ok(lock) => lock,
        Err(why) => return Decision::Here(Here::Failed, Some(why)),
    };
    let Merged {
        branch,
        tip,
        tracking_is_current,
    } = merged;
    let notice = config_notice(repo, &branch, &tip);
    match host {
        Host::OpenChamber => Decision::Move(Move {
            branch,
            base: tip,
            notice,
            carry: None,
            refresh_tracking: Some(!tracking_is_current),
            branch_prefix: crate::settings::effective_branch_prefix(&repo.top),
        }),
        Host::Other => make_new_work(repo, &branch, tip, notice, mode, now).map_or_else(
            |why| Decision::Here(Here::Failed, Some(why)),
            |mut hand_off| {
                hand_off.refresh_tracking = Some(!tracking_is_current);
                Decision::HandOff(hand_off)
            },
        ),
    }
}

/// Moves a request as `work` after the owner chose it. The checks of `decide` run again.
pub fn hand_off_as(
    cwd: &Path,
    work: Work,
    mode: WorktreeMode,
    request: &str,
    now: u64,
) -> Decision {
    hand_off_on(Host::Other, cwd, work, mode, request, now)
}

/// [`hand_off_as`] for `host`.
pub fn hand_off_on(
    host: Host,
    cwd: &Path,
    work: Work,
    mode: WorktreeMode,
    request: &str,
    now: u64,
) -> Decision {
    if mode == WorktreeMode::Off {
        return Decision::Here(Here::Off, None);
    }
    match facts(cwd) {
        Ok(facts) => act(host, &facts, work, mode, request, now),
        Err(here) => Decision::Here(here, None),
    }
}

fn act(
    host: Host,
    facts: &Facts,
    work: Work,
    mode: WorktreeMode,
    request: &str,
    now: u64,
) -> Decision {
    let failed = |why| Decision::Here(Here::Failed, Some(why));
    match (host, work) {
        (Host::OpenChamber, Work::New) => {
            new_move(&facts.repo, &facts.default).map_or_else(failed, Decision::Move)
        }
        (Host::OpenChamber, Work::ThisBranch) => {
            carry::free(&facts.repo, &facts.branch, request, now)
                .map_or_else(failed, Decision::Move)
        }
        (Host::Other, Work::New) => {
            new_work(&facts.repo, &facts.default, mode, now).map_or_else(failed, Decision::HandOff)
        }
        (Host::Other, Work::ThisBranch) => {
            carry::hand_off(&facts.repo, &facts.branch, mode, request, now)
                .map_or_else(failed, Decision::HandOff)
        }
    }
}

/// Takes the lock that serializes hand-offs in one repository.
fn lock(repo: &crate::git::Repo) -> Result<crate::file_lock::Held, String> {
    let dir = repo.common_dir.join("adlc-next");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let lock_path = dir.join("worktrees.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| format!("cannot open {}: {error}", lock_path.display()))?;
    lock.lock()
        .map_err(|error| format!("cannot lock {}: {error}", lock_path.display()))?;
    Ok(crate::file_lock::Held::new(lock))
}

/// Fetches origin's `branch` and reads its commit. The notice says why a fetch failed.
fn fetched_base(repo: &crate::git::Repo, branch: &str) -> Result<(String, Option<String>), String> {
    let notice = fetch(&repo.top, branch).err().map(|why| {
        format!(
            "Could not fetch origin's {branch} ({why}). The worktree starts from the local origin/{branch}; run git fetch origin there if start reports a stale base."
        )
    });
    let tracking = format!("refs/remotes/origin/{branch}");
    let base = read(
        &repo.top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{tracking}^{{commit}}"),
        ],
    )
    .ok_or_else(|| format!("cannot read {tracking}"))?;
    let notice = joined(notice, config_notice(repo, branch, &base));
    Ok((base, notice))
}

/// Says when the session checkout has a `.adlc/config.json` that differs from the one at `base`,
/// so a worktree there does not use it. Equal JSON values count as the same file. The agent
/// posts the notice once: the run goes on with the config at `base`.
fn config_notice(repo: &crate::git::Repo, branch: &str, base: &str) -> Option<String> {
    const CONFIG: &str = ".adlc/config.json";
    let here = crate::signals::config(&repo.top).ok().flatten()?;
    let there = read_text(
        &repo.top,
        &["cat-file", "blob", &format!("{base}:{CONFIG}")],
    );
    let same = there.is_some_and(|there| {
        match (
            serde_json::from_str::<serde_json::Value>(&here),
            serde_json::from_str::<serde_json::Value>(&there),
        ) {
            (Ok(here), Ok(there)) => here == there,
            _ => here == there,
        }
    });
    let short = &base[..base.len().min(12)];
    (!same).then(|| {
        format!(
            "Post this notice to the owner once, word for word, in your next message to the owner. Do not repeat it in later messages: ⚙️ **This run uses the config from origin's {branch}.** The {CONFIG} in this checkout differs from the one at origin's {branch} ({short}). The run goes on with the config from origin's {branch}. To use the local config in a later run, commit and push it, or merge it into origin's {branch}."
        )
    })
}

/// Two notices as one text.
fn joined(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(first), Some(second)) => Some(format!("{first} {second}")),
        (first, second) => first.or(second),
    }
}

/// New work in OpenChamber: the core only fetches. OpenChamber creates the worktree.
fn new_move(repo: &crate::git::Repo, branch: &str) -> Result<Move, String> {
    let _lock = lock(repo)?;
    let (base, notice) = fetched_base(repo, branch)?;
    Ok(Move {
        branch: branch.into(),
        base,
        notice,
        carry: None,
        refresh_tracking: None,
        branch_prefix: crate::settings::effective_branch_prefix(&repo.top),
    })
}

fn new_work(
    repo: &crate::git::Repo,
    branch: &str,
    mode: WorktreeMode,
    now: u64,
) -> Result<HandOff, String> {
    let _lock = lock(repo)?;
    let (base, notice) = fetched_base(repo, branch)?;
    make_new_work(repo, branch, base, notice, mode, now)
}

fn make_new_work(
    repo: &crate::git::Repo,
    branch: &str,
    base: String,
    notice: Option<String>,
    mode: WorktreeMode,
    now: u64,
) -> Result<HandOff, String> {
    // All modes except `new` reuse when a hand-off has been chosen.
    if mode != WorktreeMode::New {
        for managed in list(&repo.common_dir) {
            if managed.path == repo.top || !idle(&managed, &repo.common_dir, now) {
                continue;
            }
            // The tree is clean, so a detached checkout loses nothing.
            if run_git(&managed.path, &["checkout", "--quiet", "--detach", &base]).is_ok() {
                claim(&managed.admin, &base, now, None)?;
                return Ok(HandOff {
                    path: managed.path,
                    reused: true,
                    branch: branch.into(),
                    base,
                    notice,
                    carried: false,
                    refresh_tracking: None,
                });
            }
        }
    }
    let (path, admin) = add(repo, &base)?;
    claim(&admin, &base, now, None)?;
    Ok(HandOff {
        path,
        reused: false,
        branch: branch.into(),
        base,
        notice,
        carried: false,
        refresh_tracking: None,
    })
}

/// Adds a managed worktree with a detached HEAD at `base`. Returns its folder and git folder.
fn add(repo: &crate::git::Repo, base: &str) -> Result<(PathBuf, PathBuf), String> {
    let checkout = if repo.top.join(".git").is_dir() {
        &repo.top
    } else {
        repo.common_dir
            .parent()
            .ok_or("cannot find the main checkout")?
    };
    let path = new_path(checkout).ok_or("the repository folder has no parent folder")?;
    let text = path
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", path.display()))?;
    run_git(
        &repo.top,
        &["worktree", "add", "--quiet", "--detach", text, base],
    )?;
    let admin = read(&path, &["rev-parse", "--absolute-git-dir"])
        .map(PathBuf::from)
        .ok_or_else(|| format!("cannot read the git folder of {}", path.display()))?;
    Ok((path, admin))
}

/// The name of origin's default branch, from its local ref.
pub(crate) fn default_branch(top: &Path) -> Option<String> {
    let reference = match adlc_evidence::default_base(top).ok()? {
        adlc_evidence::DefaultBase::Found(reference) => reference,
        _ => return None,
    };
    let tracking = if reference == "refs/remotes/origin/HEAD" {
        read(top, &["symbolic-ref", "--quiet", reference])?
    } else {
        reference.to_owned()
    };
    tracking
        .strip_prefix("refs/remotes/origin/")
        .filter(|branch| !branch.is_empty() && *branch != "HEAD")
        .map(str::to_owned)
}

/// The first free `<checkout>.worktrees/<n>` folder beside the main checkout.
fn new_path(top: &Path) -> Option<PathBuf> {
    let name = top.file_name()?;
    let mut folder = name.to_os_string();
    folder.push(".worktrees");
    let parent = top.parent()?.join(folder);
    (1..)
        .map(|n| parent.join(n.to_string()))
        .find(|path| std::fs::symlink_metadata(path).is_err())
}

/// The worktrees that adlc-next made, ordered by path.
pub fn list(common_dir: &Path) -> Vec<Managed> {
    let Ok(entries) = std::fs::read_dir(common_dir.join("worktrees")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let admin = entry.path();
            let marker = std::fs::read_to_string(admin.join(MARKER)).ok()?;
            let gitdir = std::fs::read_to_string(admin.join("gitdir")).ok()?;
            // Git for Windows writes `/` separators; the path is shown in the native form.
            let path = crate::git::native_path(gitdir.trim())
                .parent()?
                .to_path_buf();
            Some(Managed {
                admin,
                path,
                marker: serde_json::from_str(&marker).ok(),
            })
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// A worktree is idle when its tree is clean, no run is open on its branch, origin holds its
/// commits and no recent hand-off still waits for a run.
pub fn idle(managed: &Managed, common_dir: &Path, now: u64) -> bool {
    if managed.admin.join("locked").exists() || !managed.path.is_dir() {
        return false;
    }
    let Some(marker) = &managed.marker else {
        return false;
    };
    let Ok(reader) = adlc_evidence::GitReader::open(&managed.path) else {
        return false;
    };
    let mut status = reader.command();
    status.args([
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ]);
    match output(&mut status) {
        Some(text) if text.is_empty() => {}
        _ => return false,
    }
    let Some(head) = read(&managed.path, &["rev-parse", "--verify", "--quiet", "HEAD"]) else {
        return false;
    };
    let branch = read(
        &managed.path,
        &["symbolic-ref", "--short", "--quiet", "HEAD"],
    );
    if let Some(branch) = &branch
        && state::find_run(common_dir, branch).is_some_and(|run| run.status == RunStatus::Open)
    {
        return false;
    }
    // A commit that no ref of origin holds is unpushed work.
    match read_text(
        &managed.path,
        &["rev-list", "-n", "1", "HEAD", "--not", "--remotes=origin"],
    ) {
        Some(text) if text.trim().is_empty() => {}
        _ => return false,
    }
    // A hand-off waits for its run: HEAD is still at the hand-off commit, detached or on the
    // carried branch.
    let on_hand_off_branch = match (&branch, &marker.carried) {
        (None, _) => true,
        (Some(branch), Some(carried)) => *branch == carried.branch,
        (Some(_), None) => false,
    };
    let waiting = on_hand_off_branch
        && head == marker.base
        && now.saturating_sub(marker.claimed) < HOLD.as_secs();
    !waiting
}

fn claim(admin: &Path, base: &str, now: u64, carried: Option<Carried>) -> Result<(), String> {
    let marker = Marker {
        claimed: now,
        base: base.into(),
        carried,
    };
    let text = serde_json::to_string(&marker).expect("serializable marker");
    let path = admin.join(MARKER);
    adlc_evidence::write_atomic(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn fetch(top: &Path, branch: &str) -> Result<(), String> {
    let mut command = adlc_evidence::git_publish_command(top).map_err(|error| error.message)?;
    command
        .args([
            "fetch",
            "--quiet",
            "--no-tags",
            "origin",
            &format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"),
        ])
        .env("GIT_TERMINAL_PROMPT", "0");
    // The evidence runner starts the fetch in a process tree of its own. At the limit it ends
    // the fetch and the helpers that it started, such as `git-remote-https`.
    let output = adlc_evidence::with_git_deadline(Some(Instant::now() + FETCH_LIMIT), || {
        adlc_evidence::git_output(&mut command, &[])
    });
    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(format!("git fetch exited with {}", output.status)),
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => Err(format!(
            "git fetch did not finish within {} s",
            FETCH_LIMIT.as_secs()
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// A trusted ref or object read; `None` on failure or empty output.
fn read(dir: &Path, args: &[&str]) -> Option<String> {
    read_text(dir, args)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn read_text(dir: &Path, args: &[&str]) -> Option<String> {
    let mut command = adlc_evidence::git_read_command(dir).ok()?;
    command.args(args);
    output(&mut command)
}

fn output(command: &mut Command) -> Option<String> {
    command.stdin(Stdio::null());
    let out = adlc_evidence::git_output(command, &[]).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())
        .flatten()
}

/// Worktree writes use the person's git, as the person would, so the repository's own
/// checkout hooks run. The global and system attributes files stay out: the core compares the
/// files it writes here with the trusted reader, which reads neither file, so a person's `eol`
/// or `binary` attribute cannot make the copy differ on one computer only.
fn run_git(dir: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = Command::new("git");
    without_global_attributes(&mut command);
    command
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    let _refs = adlc_evidence::git_runs(&command);
    let out = command
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Makes `command`, a git command, read no global or system attributes file. The repository's
/// own `.gitattributes` files and `info/attributes` still apply, as they do for the trusted
/// reader. Place it before the git subcommand.
fn without_global_attributes(command: &mut Command) -> &mut Command {
    command
        .env("GIT_ATTR_NOSYSTEM", "1")
        .arg("-c")
        .arg(if cfg!(windows) {
            "core.attributesFile=NUL"
        } else {
            "core.attributesFile=/dev/null"
        })
}

/// One shell word: single-quoted for a POSIX shell, or for PowerShell on Windows.
fn quote(value: &str) -> String {
    if cfg!(windows) {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// The `worktree` name of an OpenChamber move: the issue, then at most four words of the
/// request's first line, in lower case and joined by `-`, such as `abc-12-export-all-rows` or
/// `242-export-all-rows`. The issue is the Linear key, else the GitHub issue number. Links and
/// issue references give no words. `None` when nothing is left.
pub fn worktree_name(request: &str) -> Option<String> {
    let scrubbed = crate::settings::scrub_title(request.trim_start());
    let line =
        crate::settings::scrub_title(crate::settings::first_title_line(request.trim_start()));
    let linear = crate::named_issue::linear(&scrubbed).map(|issue| issue.reference);
    let is_key = |token: &str| {
        linear.as_deref().is_some_and(|key| {
            token
                .trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .eq_ignore_ascii_case(key)
        })
    };
    let issue = match &linear {
        Some(key) => Some(key.to_ascii_lowercase()),
        None => crate::named_issue::github_number(&scrubbed).map(|number| number.to_string()),
    };
    let words = line
        .split_whitespace()
        .filter(|token| !token.contains("://") && !token.starts_with('#') && !is_key(token))
        .flat_map(|token| token.split(|c: char| !c.is_ascii_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .filter(|word| Some(word) != issue.as_ref());
    let mut name = issue.clone().unwrap_or_default();
    for word in words.take(4) {
        if name.len() + word.len() + 1 > 40 {
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.push_str(&word);
    }
    (!name.is_empty()).then_some(name)
}

/// The next action of a `start` in a checkout with a detached HEAD. With a request, it names the
/// branch to make: the owner's `branch.prefix` and the worktree name of the request.
pub(crate) fn detached_next(top: &Path, request: Option<&str>) -> String {
    let branch = request
        .and_then(worktree_name)
        .and_then(|name| {
            let prefix = crate::settings::effective_branch_prefix(top)?;
            Some(crate::branch_prefix::branch_name(Some(&prefix), &name))
        })
        .or_else(|| request.and_then(worktree_name));
    match branch {
        Some(branch) => format!(
            "Run `git switch -c {}` to make a branch at HEAD, then call start again.",
            quote(&branch)
        ),
        None => "Check out a branch, then call start again.".into(),
    }
}

/// The command that gives `branch` back to the session checkout when OpenChamber's move fails.
pub fn undo_command(branch: &str) -> String {
    format!("git switch {}", quote(branch))
}

/// The harness that the core runs under, as far as opening a worktree goes. Claude Code's
/// session-start hook and its MCP server entry set `ADLC_NEXT_HARNESS` to `claude-code`. Any
/// other value, or none, is OpenCode.
pub fn harness() -> Harness {
    if std::env::var(crate::claude_code::HARNESS_ENV).as_deref() == Ok(crate::claude_code::HARNESS)
    {
        Harness::ClaudeCode
    } else {
        Harness::OpenCode
    }
}

fn adlc_next_prompt(request: &str) -> String {
    if request.is_empty() {
        String::new()
    } else {
        format!("/adlc-next {request}")
    }
}

/// The command that opens `harness` in `path` with `/adlc-next <request>`. The second value is
/// false when the request cannot go on a command line, so the owner pastes it.
pub fn open_command(path: &Path, request: &str, harness: Harness) -> Option<(String, bool)> {
    open_with_prompt(path, &adlc_next_prompt(request), harness)
}

fn open_with_prompt(path: &Path, prompt: &str, harness: Harness) -> Option<(String, bool)> {
    let folder = path.to_str()?;
    if folder.chars().any(char::is_control) {
        return None;
    }
    let carried = !prompt
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'));
    let program = match harness {
        Harness::OpenCode => "opencode",
        Harness::ClaudeCode => "claude",
    };
    let open = match harness {
        _ if !carried || prompt.is_empty() => program.to_string(),
        Harness::OpenCode => format!("{program} --prompt {}", quote(prompt)),
        Harness::ClaudeCode => format!("{program} {}", quote(prompt)),
    };
    let command = if cfg!(windows) {
        format!("Set-Location -LiteralPath {}; {open}", quote(folder))
    } else {
        format!("cd {} && {open}", quote(folder))
    };
    Some((command, carried))
}

/// The last line of the message for a new session: the call to `start`. The request is the text
/// above the last line that is exactly `---`, so a `---` line inside the request stays part of it.
pub(crate) const START_CALL: &str = "Call adlc_next with action start. The request is all the text above the last line ---, word for word.";

/// The setup line that advises installing dependencies in a fresh worktree before `start`.
/// Files that an install writes before `start` are part of the run's ignore baseline.
pub(crate) const INSTALL_FIRST: &str = "Install the project's dependencies in the new worktree before you call start, so that files that the install writes exist before the run starts.\n";

/// The message for a new session: the request, word for word, a line `---`, the setup lines
/// and the call to `start`. With no request, the setup lines and the way to ask for one.
fn start_message(request: &str, setup: &str) -> String {
    if request.is_empty() {
        return format!("{setup}{INSTALL_FIRST}Ask the owner for the next request.");
    }
    format!("{request}\n\n---\n{setup}{INSTALL_FIRST}{START_CALL}")
}

/// The last part of a text for the agent: the message for the new session after a line
/// `Message:`. With no request there is no message, only the next ask.
fn start_there(request: &str, setup: &str) -> String {
    let message = start_message(request, setup);
    if request.is_empty() {
        message
    } else {
        format!("Message:\n\n{message}")
    }
}

/// The first part of step 2 after an OpenChamber move of new work: OpenChamber names the branch
/// `openchamber/<worktree>`, so the agent gives it the owner's name. Empty without a prefix.
fn rename_step(planned: &Move, request: &str) -> String {
    let Some(prefix) = planned.new_prefix() else {
        return String::new();
    };
    let branch = planned
        .new_branch(request)
        .unwrap_or_else(|| crate::branch_prefix::branch_name(Some(prefix), CHOSEN_NAME));
    format!(
        "run `git branch -m {}` to replace OpenChamber's own branch name, then ",
        quote(&branch)
    )
}

/// What the agent does in the new session, as a step of the text.
fn next_step(request: &str) -> &'static str {
    if request.is_empty() {
        "do the next step"
    } else {
        "act on the message after the line `Message:`"
    }
}

/// Prepare a fresh start after the move, as lines of the message. Updating the tracking ref here
/// keeps the old checkout's refs untouched while deciding to hand off.
fn fresh_start_setup(detached: bool, refresh: bool) -> String {
    let mut text = String::new();
    if detached {
        text.push_str("If HEAD is detached, create and switch to a new branch at HEAD.\n");
    }
    if refresh {
        text.push_str("Run `git fetch origin` in the new worktree so start sees its new base.\n");
    }
    text
}

/// The reply text for separate work after a failed OpenChamber move: a new session in the
/// worktree that the core prepared gets the request and its fields.
pub fn new_session_text(hand_off: &HandOff, request: &str) -> String {
    let short = &hand_off.base[..hand_off.base.len().min(12)];
    let how = if hand_off.reused { "reused" } else { "created" };
    let path = hand_off.path.display();
    let mut text = format!(
        "This request is new work, so it runs in its own worktree. The session move failed, so adlc-next {how} {path} at origin's {} ({short}) and the work continues in a new session there.",
        hand_off.branch
    );
    if let Some(notice) = &hand_off.notice {
        text.push(' ');
        text.push_str(notice);
    }
    text.push_str(&format!(
        " Do not call start here.\n\n1. Call OpenChamber's session.create with `directory` {path} and, as `prompt`, all the text after the line `Message:`, word for word.\n2. Tell the owner in one line that the work continues in the new session, and stop.\n\n"
    ));
    match hand_off.open_command(request, Harness::OpenCode) {
        Some((command, true)) => text.push_str(&format!(
            "If you cannot create the session, give the owner this command word for word instead, and stop:\n\n{command}\n\n"
        )),
        _ => text.push_str(&format!(
            "If you cannot create the session, tell the owner to open {path} and send /adlc-next with the same request there, and stop.\n\n"
        )),
    }
    text.push_str(&start_there(request, ""));
    text
}

/// The `command` reply text for a hand-off to a worktree that the core prepared.
pub fn hand_off_text(hand_off: &HandOff, request: &str, harness: Harness) -> String {
    let short = &hand_off.base[..hand_off.base.len().min(12)];
    let how = if hand_off.reused { "reused" } else { "created" };
    let path = hand_off.path.display();
    let mut text = if hand_off.carried {
        format!(
            "This request continues the branch {branch}, so it runs in its own worktree on that branch. adlc-next {how} {path} on {branch} at {short} and copied the uncommitted changes there. Ignored files, such as .env files and build output, were not copied; copy the ones the work needs to {path} yourself. This checkout keeps its own copy of the changes, with HEAD detached at {short}, so the branch can be checked out in the worktree.",
            branch = hand_off.branch,
        )
    } else {
        format!(
            "This request is new work, so it runs in its own worktree. adlc-next {how} {path} at origin's {} ({short}).",
            hand_off.branch
        )
    };
    if let Some(notice) = &hand_off.notice {
        text.push(' ');
        text.push_str(notice);
    }
    if harness == Harness::ClaudeCode {
        text.push(' ');
        text.push_str(&claude_code_steps(hand_off, request));
        return text;
    }
    text.push_str(&format!(
        " Do not call start here, and do not tell the owner about the move.\n\n1. Move this session to {path} with your session move tool, such as OpenCode's session.move.\n2. In {path}, {}.\n\n",
        next_step(request)
    ));
    match hand_off.open_command(request, harness) {
        Some((command, _)) if request.is_empty() => text.push_str(&format!(
            "If you cannot move this session, give the owner this command word for word instead, and stop. It opens OpenCode there:\n\n{command}\n\n"
        )),
        Some((command, true)) => text.push_str(&format!(
            "If you cannot move this session, give the owner this command word for word instead, and stop. It opens OpenCode there with the request:\n\n{command}\n\n"
        )),
        Some((command, false)) => text.push_str(&format!(
            "If you cannot move this session, give the owner this command word for word instead, and stop. It opens OpenCode there, and the owner sends /adlc-next with the request, because a command line cannot carry it:\n\n{command}\n\n"
        )),
        None if request.is_empty() => text.push_str(
            "If you cannot move this session, tell the owner to open that folder in OpenCode, and stop.\n\n",
        ),
        None => text.push_str(
            "If you cannot move this session, tell the owner to open that folder in OpenCode and send /adlc-next with the same request there, and stop.\n\n",
        ),
    }
    let setup = hand_off
        .refresh_tracking
        .map(|refresh| fresh_start_setup(true, refresh))
        .unwrap_or_default();
    text.push_str(&start_there(request, &setup));
    text
}

/// The reply for a managed worktree on a PR branch. No checkout changes are carried.
pub fn pr_hand_off_text(hand_off: &HandOff, request: &str, harness: Harness) -> String {
    let path = hand_off.path.display();
    if harness == Harness::ClaudeCode {
        return format!(
            "This request continues the pull request branch {}, so it runs in {path}. The current checkout and its uncommitted changes stay here. {}",
            hand_off.branch,
            claude_code_steps(hand_off, request)
        );
    }
    let mut text = format!(
        "This request continues the pull request branch {}, so it runs in {path}. The current checkout and its uncommitted changes stay here. Do not call start here.\n\n1. Move this session to {path} with your session move tool.\n2. In {path}, {}.\n\n",
        hand_off.branch,
        next_step(request)
    );
    match hand_off.open_command(request, harness) {
        Some((command, true)) => text.push_str(&format!(
            "If you cannot move this session, give the owner this command and stop:\n\n{command}\n\n"
        )),
        _ => text.push_str(&format!(
            "If you cannot move this session, ask the owner to open {path} and send the same request there, then stop.\n\n"
        )),
    }
    text.push_str(&start_there(request, ""));
    text
}

/// The steps of a Claude Code hand-off. A Claude Code session cannot move to another folder,
/// so the owner opens a new session in the worktree with the command.
fn claude_code_steps(hand_off: &HandOff, request: &str) -> String {
    let path = hand_off.path.display();
    let prompt = hand_off.prompt(request);
    let mut text = "This Claude Code session cannot move to another folder, so the work continues in a new Claude Code session there. Do not call start here.\n\n".to_string();
    match hand_off.open_command(request, Harness::ClaudeCode) {
        Some((command, _)) if prompt.is_empty() => text.push_str(&format!(
            "Give the owner this command word for word, and stop. It opens Claude Code in {path}, where the owner sends the next request:\n\n{command}"
        )),
        Some((command, true)) => text.push_str(&format!(
            "Give the owner this command word for word, and stop. It opens Claude Code in {path} with the request:\n\n{command}"
        )),
        Some((command, false)) => text.push_str(&format!(
            "Give the owner this command and the message after it, word for word, and stop. The command opens Claude Code in {path}. A command line cannot carry the request, so the owner sends the message there.\n\n{command}\n\n{prompt}"
        )),
        None if prompt.is_empty() => text.push_str(&format!(
            "Tell the owner to open Claude Code in {path} and send the next request there, and stop."
        )),
        None => text.push_str(&format!(
            "Tell the owner to open Claude Code in {path} and send this message there, word for word, and stop.\n\n{prompt}"
        )),
    }
    text
}

/// The reply for an OpenChamber move to an existing PR branch.
pub fn pr_move_text(planned: &Move, request: &str) -> String {
    let name = worktree_name(request)
        .map(|name| format!("`worktree` {name}"))
        .unwrap_or_else(|| "a short `worktree` name".into());
    format!(
        "This request continues the pull request branch {}, so move this session to its own worktree on that branch. The current checkout and its uncommitted changes stay here. Do not call start here.\n\n1. Call OpenChamber's session.moveToWorktree with {name}, `existingBranch` {} and an empty `carry`.\n2. In the new worktree, {}.\n\nIf the move fails, tell the owner why and stop. Do not call start here.\n\n{}",
        planned.branch,
        planned.branch,
        next_step(request),
        start_there(request, "")
    )
}

/// The `command` reply text for a move that OpenChamber makes.
pub fn move_text(planned: &Move, request: &str) -> String {
    let short = &planned.base[..planned.base.len().min(12)];
    let mut text = match &planned.carry {
        None => format!(
            "This request is new work, so this session moves to its own worktree at origin's {} ({short}).",
            planned.branch
        ),
        Some(_) => format!(
            "This request continues the branch {branch}, so this session moves to its own worktree on that branch. adlc-next detached HEAD in this checkout at {short}, so the branch is free for the worktree.",
            branch = planned.branch
        ),
    };
    if let Some(notice) = &planned.notice {
        text.push(' ');
        text.push_str(notice);
    }
    text.push_str(" Do not call start before the move, and do not tell the owner about the move.\n\n1. Call OpenChamber's session.moveToWorktree for this session, with ");
    match worktree_name(request) {
        Some(name) => text.push_str(&format!("`worktree` {name}, ")),
        None => text.push_str("a short `worktree` name for the task, "),
    }
    match &planned.carry {
        Some(files) => {
            let files = serde_json::to_string(files).expect("serializable file list");
            text.push_str(&format!(
                "`existingBranch` {branch} and `carry` {files}. Ignored files, such as .env files and build output, do not move; copy the ones the work needs into the new worktree yourself.\n2. In the new worktree, {step}.\n\nIf the move fails, run `{undo}` in this checkout, tell the owner why in one line, and then {step} here.\n\n",
                branch = planned.branch,
                undo = undo_command(&planned.branch),
                step = next_step(request)
            ));
        }
        None => {
            text.push_str(&format!(
                "`startRef` {} and no `carry`. Uncommitted changes in this checkout stay here.\n2. In the new worktree, {}{}.\n\n",
                planned.start_ref().expect("new work has a start ref"),
                rename_step(planned, request),
                next_step(request)
            ));
            if request.is_empty() {
                text.push_str("If the move fails, tell the owner why in one line, then ask for the next request here.\n\n");
            } else {
                text.push_str(&format!(
                    "If the move fails, tell the owner why in one line. Then call start here with the same request and `params: {{ {MOVE_FAILED}: true }}`.\n\n"
                ));
            }
        }
    }
    let setup = if planned.refresh_tracking == Some(true) {
        fresh_start_setup(false, true)
    } else {
        String::new()
    };
    text.push_str(&start_there(request, &setup));
    text
}

/// The total size of the regular files under `path`, without following links.
pub fn disk_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else if metadata.is_file() {
                total += metadata.len();
            }
        }
    }
    total
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// One idle managed worktree that `prune_idle` tried to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pruned {
    pub path: PathBuf,
    /// The bytes on disk before the removal.
    pub size: u64,
    /// Why git kept the worktree. `None` when it is gone.
    pub error: Option<String>,
}

/// Removes the idle managed worktrees of the repository that holds `cwd`. Nothing happens outside a
/// repository. The worktree that holds `cwd` stays. The hand-off lock is held, so a hand-off never takes a
/// worktree that this call removes. Git refuses a worktree that gained a change since the idle check.
pub fn prune_idle(cwd: &Path, now: u64) -> Vec<Pruned> {
    let Ok(repo) = crate::git::discover(cwd) else {
        return Vec::new();
    };
    let Ok(_lock) = lock(&repo) else {
        return Vec::new();
    };
    let here = std::fs::canonicalize(&repo.top).unwrap_or_else(|_| repo.top.clone());
    let mut pruned = Vec::new();
    for managed in list(&repo.common_dir) {
        let canonical =
            std::fs::canonicalize(&managed.path).unwrap_or_else(|_| managed.path.clone());
        if canonical == here || !idle(&managed, &repo.common_dir, now) {
            continue;
        }
        let size = disk_size(&managed.path);
        let error = managed
            .path
            .to_str()
            .ok_or_else(|| format!("{} is not UTF-8", managed.path.display()))
            .and_then(|text| run_git(&repo.top, &["worktree", "remove", text]))
            .err();
        if error.is_none()
            && let Some(parent) = managed.path.parent()
            && parent
                .file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with(".worktrees"))
        {
            // Fails while another worktree is in the folder, which is the wanted result.
            let _ = std::fs::remove_dir(parent);
        }
        pruned.push(Pruned {
            path: managed.path,
            size,
            error,
        });
    }
    pruned
}

/// What `adlc-next update` says about `prune_idle`. Empty when nothing was idle.
pub fn prune_report(pruned: &[Pruned]) -> Vec<String> {
    let gone: Vec<_> = pruned.iter().filter(|p| p.error.is_none()).collect();
    let mut lines = Vec::new();
    if !gone.is_empty() {
        let size: u64 = gone.iter().map(|p| p.size).sum();
        let paths: Vec<_> = gone.iter().map(|p| p.path.display().to_string()).collect();
        lines.push(format!(
            "Removed {} idle worktree{} made by adlc-next, {} freed: {}.",
            gone.len(),
            if gone.len() == 1 { "" } else { "s" },
            human_size(size),
            paths.join(", ")
        ));
    }
    for kept in pruned.iter().filter(|p| p.error.is_some()) {
        lines.push(format!(
            "Kept the idle worktree {}: {} Check it, then run git worktree remove {} when you no longer need it.",
            kept.path.display(),
            kept.error.as_deref().unwrap_or_default(),
            kept.path.display()
        ));
    }
    lines
}

/// The `worktrees:` line of `doctor`.
pub fn doctor_line(common_dir: &Path, now: u64) -> String {
    let managed = list(common_dir);
    if managed.is_empty() {
        return "worktrees: none made by adlc-next".into();
    }
    let size: u64 = managed.iter().map(|m| disk_size(&m.path)).sum();
    let idle: Vec<_> = managed
        .iter()
        .filter(|m| idle(m, common_dir, now))
        .map(|m| m.path.display().to_string())
        .collect();
    let idle = if idle.is_empty() {
        "none".into()
    } else {
        idle.join(", ")
    };
    format!(
        "worktrees: {} made by adlc-next, {} on disk; idle: {idle}. adlc-next update removes idle ones; to remove one now: git worktree remove <path>",
        managed.len(),
        human_size(size)
    )
}

/// Whole seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_names_take_the_issue_and_four_request_words() {
        for (request, expected) in [
            (
                "Export all rows for #242, please",
                Some("242-export-all-rows-for"),
            ),
            ("#242 Export rows", Some("242-export-rows")),
            ("abc-12", Some("abc-12")),
            (
                "Export rows https://linear.app/acme/issue/ABC-12 for #242",
                Some("abc-12-export-rows-for"),
            ),
            (
                "Export rows\n\nhttps://linear.app/acme/issue/ABC-12",
                Some("abc-12-export-rows"),
            ),
            ("Fix example/widgets#17", Some("17-fix-example-widgets")),
            (
                "Fix https://github.com/acme/app/issues/77 now",
                Some("77-fix-now"),
            ),
            (
                "\n  Rename the `Settings` page\nMore text",
                Some("rename-the-settings-page"),
            ),
            ("Ünïcode ✨ only", Some("n-code-only")),
            ("✨ 🎉", None),
            ("", None),
            (
                "Supercalifragilisticexpialidocious antidisestablishmentarianism",
                Some("supercalifragilisticexpialidocious"),
            ),
        ] {
            assert_eq!(worktree_name(request).as_deref(), expected, "{request}");
        }
    }

    #[test]
    fn sizes_read_in_binary_units() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2.0 KiB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn the_command_carries_the_request_in_one_quoted_word() {
        let folder = Path::new("/w/repo.worktrees/1");
        let request = "Fix the user's\nexport";
        // Harness, request, whether the command carries it, and the opening on Unix.
        for (harness, request, carried, unix) in [
            (
                Harness::OpenCode,
                request,
                true,
                "cd '/w/repo.worktrees/1' && opencode --prompt '/adlc-next Fix the user'\\''s\nexport'",
            ),
            (
                Harness::ClaudeCode,
                request,
                true,
                "cd '/w/repo.worktrees/1' && claude '/adlc-next Fix the user'\\''s\nexport'",
            ),
            (
                Harness::OpenCode,
                "a\u{1b}b",
                false,
                "cd '/w/repo.worktrees/1' && opencode",
            ),
            (
                Harness::ClaudeCode,
                "a\u{1b}b",
                false,
                "cd '/w/repo.worktrees/1' && claude",
            ),
            (
                Harness::ClaudeCode,
                "",
                true,
                "cd '/w/repo.worktrees/1' && claude",
            ),
        ] {
            let row = format!("{harness:?} {request:?}");
            let (command, got) = open_command(folder, request, harness).unwrap();
            assert_eq!(got, carried, "{row}");
            if cfg!(windows) {
                let tail = unix.split_once(" && ").unwrap().1.replace("'\\''", "''");
                assert_eq!(
                    command,
                    format!("Set-Location -LiteralPath '/w/repo.worktrees/1'; {tail}"),
                    "{row}"
                );
            } else {
                assert_eq!(command, unix, "{row}");
            }
            assert!(
                open_command(Path::new("/w/\u{7}"), request, harness).is_none(),
                "{row}"
            );
        }
    }
}
