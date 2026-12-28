//! Read-only snapshots of local runs across registered repositories.
pub mod actions;
pub mod chat;
pub mod claude_code;
pub mod derive;
pub mod export;
pub mod keys;
pub mod live;
pub mod opencode;
pub mod render;
pub mod repo_settings;
pub mod repos;
pub mod starting;
pub mod stats;
pub mod view;
pub mod web;
pub mod web_chat;
pub mod width;

#[cfg(test)]
mod tests;

pub use crate::team_review::Review as PlanReview;
use crate::{
    refusal::Refusal,
    state::{self, RunState, RunStatus, WaitingFor},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// All dashboard clock values and thresholds are Unix milliseconds.
pub const IDLE_AFTER: u64 = 5 * 60 * 1000;
pub const STALL_AFTER: u64 = 30 * 60 * 1000;
pub const ABANDON_AFTER: u64 = 7 * 24 * 60 * 60 * 1000;
pub const DONE_AFTER: u64 = 24 * 60 * 60 * 1000;
/// The time an open step takes when no earlier run of the repository has finished it.
pub const STEP_TYPICAL: u64 = 10 * 60 * 1000;
/// The least time that a step weighs in the progress of a run, so a step that takes no
/// measurable time still counts and no weight is zero.
pub const STEP_LEAST: u64 = 1000;
/// The part of a step, in thousandths, that the progress shows at the step's typical time.
const PART_AT_TYPICAL: u128 = 900;
/// How long the dashboard keeps the step times that it reads from a repository's logs.
const STEP_TIMES_KEPT: u64 = 60 * 1000;
/// The load for each CPU at which the dashboard warns that the machine is under heavy load. It
/// is the threshold of the run report's note (contract §7.2, "Run conditions").
pub const HEAVY_LOAD: f64 = 1.0;
/// Once shown, the live view keeps the heavy-load warning until the load falls below this, so
/// it does not flicker around [`HEAVY_LOAD`].
pub const HEAVY_LOAD_CLEARS: f64 = 0.8;
/// The code of the heavy-load warning.
pub const HEAVY_LOAD_CODE: &str = "heavy-load";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Stalled,
    Failed,
    /// `start` has made the run folder, but has not yet saved `state.json`.
    Starting,
    Working,
    Idle,
    /// The owner stopped the run. `adlc-next resume` can open it again.
    Stopped,
    Done,
    Abandoned,
}
impl State {
    /// The state of a run that shows activity outside its log: a running `done` check or a busy
    /// session. An idle or stalled run is working then; any other state stays.
    pub fn active(self) -> Self {
        match self {
            Self::Idle | Self::Stalled => Self::Working,
            other => other,
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Stalled | Self::Failed => "stalled-failed",
            Self::Starting | Self::Working | Self::Idle => "active",
            Self::Stopped => "stopped",
            Self::Done => "done",
            Self::Abandoned => "abandoned",
        }
    }
    fn rank(self) -> usize {
        GROUPS
            .iter()
            .position(|g| *g == self.group())
            .expect("known group")
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Stalled => "stalled",
            Self::Failed => "failed",
            Self::Starting => "starting",
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Stopped => "stopped",
            Self::Done => "done",
            Self::Abandoned => "abandoned",
        }
    }
}
const GROUPS: [&str; 6] = [
    "waiting",
    "stalled-failed",
    "active",
    "stopped",
    "done",
    "abandoned",
];

#[derive(Debug, Serialize)]
pub struct Dashboard {
    pub ok: bool,
    pub version: u32,
    pub now: u64,
    pub warnings: Vec<Warning>,
    pub repos: Vec<Repository>,
    pub groups: Vec<Group>,
    pub hidden: Hidden,
    pub runs: Vec<Row>,
    /// The load for each CPU of the machine when the snapshot was taken, not rounded. Only the
    /// live view uses it, to keep the heavy-load warning between refreshes.
    #[serde(skip)]
    pub load: Option<f64>,
}
#[derive(Debug, Serialize)]
pub struct Warning {
    pub code: &'static str,
    pub message: String,
    pub next: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    #[serde(serialize_with = "lossy_path")]
    pub common_dir: PathBuf,
    pub name: String,
    pub found: bool,
}
#[derive(Debug, Serialize)]
pub struct Group {
    pub id: &'static str,
    pub count: usize,
}
#[derive(Debug, Default, Serialize)]
pub struct Hidden {
    pub done: usize,
    pub stopped: usize,
    pub abandoned: usize,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub eval: bool,
    pub n: usize,
    pub group: &'static str,
    pub state: State,
    pub repo: String,
    #[serde(serialize_with = "lossy_path")]
    pub common_dir: PathBuf,
    pub run: String,
    pub branch: Option<String>,
    pub request: String,
    pub status: RunStatus,
    pub waiting_for: WaitingFor,
    pub steps: Vec<String>,
    pub step: Option<Step>,
    pub progress: Progress,
    pub times: Times,
    pub questions: Vec<Question>,
    pub away_answers: Vec<crate::state::Answer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_review: Option<PlanReview>,
    /// The `runningCheck` of `status`: what a running `done` call checks now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_check: Option<Value>,
    /// The `mutantLeftover` of `status`: a mutant that a crash left in a source file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mutant_leftover: Option<Value>,
    pub handover: Option<String>,
    /// The harness that started the run: `claude-code` or `opencode`. A run file from an
    /// older core names none, so a run with no session-start record counts as OpenCode.
    pub harness: Option<&'static str>,
    pub session: Session,
    #[serde(serialize_with = "lossy_optional_path")]
    pub folder: Option<PathBuf>,
    pub open: Option<Open>,
    /// The branch's page on the repository's GitHub origin. Only the expanded live row uses it.
    #[serde(skip)]
    pub branch_url: Option<String>,
    /// The pull request that the run opened: its draft before review, or the one that run state
    /// or `pull-request.json` records. Absent before the pull request exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<crate::state::PullRequestRef>,
    /// The run's base commit from `signals.json`, for the host's change view. Absent when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The run branch head that ADLC last pushed, for the host's change view. Absent until a push.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// The estimated part of the whole run that is done, in thousandths: see [`run_part`].
    /// `None` when it was not estimated: the progress then counts completed steps only. Only
    /// the live view and the table use it.
    #[serde(skip)]
    pub run_part: Option<u16>,
    /// The Phase text of a row that the live view shows for a request it sent, before ADLC
    /// saves the run. `None` for every run that ADLC knows.
    #[serde(skip)]
    pub placeholder: Option<String>,
    /// Whether something is off with the run: a refused try or a failure that the agent is
    /// fixing at the current step, or a stop for a problem.
    pub health: Health,
}

/// How the run is going, for the colour of its progress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Health {
    /// Nothing is off.
    #[default]
    Ok,
    /// The current step refused a try, or repeats a failure, and the agent is fixing it.
    Warning,
    /// The run stopped or waits for a person because of a problem.
    Error,
}
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub index: usize,
    pub label: String,
    pub id: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Times {
    pub started: u64,
    pub last_event: u64,
    pub step_since: u64,
    /// The time that the open step waited for the owner in waits that have ended. The step's
    /// clock leaves it out.
    #[serde(skip)]
    pub step_owner_wait: u64,
    pub waiting_since: Option<u64>,
    pub finished: Option<u64>,
    /// When the owner stopped the run. Only a stopped run has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<u64>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Question {
    pub id: String,
    pub text: String,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct Session {
    pub holder: String,
    pub open: String,
    /// The recorded leader chat of `open` (or of `holder`), when a leader chat owns the run.
    /// While the run waits for the owner, the owner's prompt appears in this chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leader: Option<String>,
    pub gone: Option<bool>,
    pub busy: Option<bool>,
    /// The session name. Claude Code sessions only: the live view gets OpenCode names from
    /// the OpenCode server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The input, cache and output tokens of the session. Claude Code sessions only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// The other OpenCode sessions that work for the run: the sessions between the open
    /// session and the holder, the holder, and the bound child, builder and planner. The run
    /// is busy when one of them is busy. Only the live view and the table use it.
    #[serde(skip)]
    pub watch: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Open {
    pub command: Vec<String>,
    #[serde(serialize_with = "lossy_path")]
    pub cwd: PathBuf,
}
impl Row {
    /// Keep these state-qualified keys between refreshes. A state change invalidates
    /// the old position, including working -> idle within the same group.
    pub fn key(&self) -> String {
        let path: String = self
            .common_dir
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("{path}:{}:{}", self.run, self.state.name())
    }
    fn time_key(&self) -> u64 {
        match self.state {
            State::Waiting => self.times.waiting_since.unwrap_or(self.times.last_event),
            State::Done => self.times.finished.unwrap_or(self.times.last_event),
            State::Stopped => self.times.stopped.unwrap_or(self.times.last_event),
            _ => self.times.last_event,
        }
    }
}

fn lossy_path<S: serde::Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

fn lossy_optional_path<S: serde::Serializer>(
    path: &Option<PathBuf>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    path.as_ref()
        .map(|p| p.to_string_lossy())
        .serialize(serializer)
}

/// Preserve survivors in their previous order, inserting new or changed rows at
/// their time key without reordering survivors. Groups always take precedence.
pub fn order(prev: &[String], mut rows: Vec<Row>) -> Vec<Row> {
    let compare = |a: &Row, b: &Row| {
        let times = if matches!(
            a.state,
            State::Starting | State::Working | State::Idle | State::Stopped | State::Done
        ) {
            b.time_key().cmp(&a.time_key())
        } else {
            a.time_key().cmp(&b.time_key())
        };
        times
            .then_with(|| a.run.cmp(&b.run))
            .then_with(|| a.common_dir.cmp(&b.common_dir))
    };
    let mut result = Vec::new();
    for (rank, group) in GROUPS.iter().enumerate() {
        let mut pending = Vec::new();
        let mut stable = Vec::new();
        for row in rows.drain(..) {
            if row.state.rank() == rank {
                pending.push(row);
            } else {
                stable.push(row);
            }
        }
        rows = stable;
        let mut retained = Vec::new();
        for key in prev {
            if let Some(i) = pending.iter().position(|r| r.key() == *key) {
                retained.push(pending.remove(i));
            }
        }
        pending.sort_by(compare);
        for row in pending {
            let at = retained
                .iter()
                .position(|r| compare(&row, r).is_lt())
                .unwrap_or(retained.len());
            retained.insert(at, row);
        }
        for row in &mut retained {
            row.group = group;
        }
        result.extend(retained);
    }
    // A placeholder for a request that ADLC has not saved yet takes no number, so the numbers
    // of saved runs stay the same while it shows.
    let mut n = 0;
    for row in &mut result {
        row.n = if row.placeholder.is_some() {
            0
        } else {
            n += 1;
            n
        };
    }
    result
}

/// `list` is explicit so callers and tests can disable all personal-state reads.
/// An absent current repository is fine: registered repositories still work.
pub fn collect(cwd: &Path, list: Option<&Path>, all: bool, now: u64) -> Result<Dashboard, Refusal> {
    let mut warnings = Vec::new();
    let mut paths = match list {
        None => vec![],
        Some(path) => repos::read(path).unwrap_or_else(|e| {
            let next = if e.kind() == std::io::ErrorKind::InvalidData {
                format!("Fix {} as a JSON object with a repos array of paths, or start a run to archive invalid JSON and create a fresh list.", path.display())
            } else {
                format!("Fix the file type, permissions or I/O problem at {} ({e}), then retry adlc-next dashboard.", path.display())
            };
            warnings.push(Warning {
                code: "repos-unreadable",
                message: format!("Cannot read the repository list at {}: {e}.", path.display()),
                next,
            });
            vec![]
        }),
    };
    if let Some(list) = list {
        paths.retain(|path| repos::kept(path, list));
    }
    // The current repository always shows, even in a temporary folder.
    if let Ok(repo) = crate::git::discover(cwd) {
        paths.push(repo.common_dir);
    }
    // Resolve existing aliases in memory; keep missing paths in the index.
    for path in &mut paths {
        if let Ok(real) = path.canonicalize() {
            *path = crate::git::plain_path(real);
        }
    }
    paths.sort();
    paths.dedup();
    let mut repositories = Vec::new();
    let mut rows = Vec::new();
    let mut newest = BTreeMap::new();
    let mut hidden = Hidden::default();
    for common in paths {
        let worktrees = worktrees(&common);
        let name = worktrees
            .first()
            .map(|(p, _)| p.as_path())
            .or_else(|| common.parent())
            .and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let repo = Repository {
            found: common.is_dir(),
            name,
            common_dir: common,
        };
        // Read the origin and the step times once per repository, and only when it has a row.
        let mut origin: Option<Option<String>> = None;
        let mut typical: Option<crate::typical_times::Typical> = None;
        if repo.found
            && let Ok(entries) = std::fs::read_dir(state::runs_dir(&repo.common_dir))
        {
            for entry in entries.flatten() {
                let run = entry.file_name().to_string_lossy().into_owned();
                if !crate::ids::is_ticket_id(&run) || !entry.path().is_dir() {
                    continue;
                }
                let dir = state::run_dir(&repo.common_dir, &run);
                match state::load(&repo.common_dir, &run) {
                    Ok(st) => {
                        if let Some(branch) = &st.branch {
                            newest
                                .entry((repo.common_dir.clone(), branch.clone()))
                                .and_modify(|r: &mut String| {
                                    if *r < run {
                                        *r = run.clone();
                                    }
                                })
                                .or_insert(run);
                        }
                        if !all
                            && matches!(st.status, RunStatus::Finished | RunStatus::Stopped)
                            && !derive::undo_stopped(&st)
                            && state_file_is_old(&dir, now)
                        {
                            if st.status == RunStatus::Stopped {
                                hidden.stopped += 1;
                            } else {
                                hidden.done += 1;
                            }
                            continue;
                        }
                        if let Some(mut row) = row(&repo, &dir, &st, &worktrees, now, true) {
                            let slug = origin.get_or_insert_with(|| github_slug(&repo.common_dir));
                            row.branch_url = slug
                                .as_deref()
                                .zip(row.branch.as_deref())
                                .map(|(slug, branch)| branch_url(slug, branch));
                            if row.state != State::Done && row.progress.done < row.progress.total {
                                let typical = typical
                                    .get_or_insert_with(|| step_times(&repo.common_dir, now));
                                row.run_part = run_part(&row, typical, now);
                            }
                            rows.push(row);
                        }
                    }
                    Err(_) if dir.join("state.json").exists() => rows.push(unreadable(&repo, run)),
                    // A start that has not yet persisted its state shows from its note.
                    Err(_) => rows.extend(starting::row(&repo, &dir, run, now)),
                }
            }
        }
        repositories.push(repo);
    }
    // A newer run clears failure even when that newer run has already stopped.
    rows.retain(|row| {
        if row.state == State::Failed
            && row.status != RunStatus::Stopped
            && row.branch.as_ref().is_some_and(|b| {
                newest
                    .get(&(row.common_dir.clone(), b.clone()))
                    .is_some_and(|run| run > &row.run)
            })
        {
            return false;
        }
        if !all
            && row.state == State::Done
            && now.saturating_sub(row.times.finished.unwrap_or(row.times.last_event)) >= DONE_AFTER
        {
            hidden.done += 1;
            return false;
        }
        if !all
            && row.state == State::Stopped
            && now.saturating_sub(row.times.stopped.unwrap_or(row.times.last_event)) >= DONE_AFTER
        {
            hidden.stopped += 1;
            return false;
        }
        if !all && row.state == State::Abandoned {
            hidden.abandoned += 1;
            return false;
        }
        true
    });
    let runs = order(&[], rows);
    let groups = GROUPS
        .iter()
        .map(|id| Group {
            id,
            count: runs.iter().filter(|r| r.group == *id).count(),
        })
        .collect();
    let load = crate::host_load::load_per_cpu_now();
    if heavy_load(load, false) {
        warnings.push(heavy_load_warning(load));
    }
    Ok(Dashboard {
        ok: true,
        version: 1,
        now,
        warnings,
        repos: repositories,
        groups,
        hidden,
        runs,
        load,
    })
}

/// Whether the machine counts as under heavy load at the load for each CPU `load`. It does from
/// [`HEAVY_LOAD`]. When it did already (`was`), it still does down to [`HEAVY_LOAD_CLEARS`].
pub fn heavy_load(load: Option<f64>, was: bool) -> bool {
    load.is_some_and(|load| load >= if was { HEAVY_LOAD_CLEARS } else { HEAVY_LOAD })
}

/// The heavy-load warning for the load for each CPU `load`, as a percentage of the machine's
/// CPUs: a load of 1.6 for each CPU reads "CPU at 160%".
pub fn heavy_load_warning(load: Option<f64>) -> Warning {
    let percent = load.map_or(String::new(), |load| {
        format!(" (CPU at {}%)", (load * 100.0).round() as u64)
    });
    Warning {
        code: HEAVY_LOAD_CODE,
        message: format!(
            "Your machine is under heavy load{percent}. ADLC may be slower than usual."
        ),
        next: String::new(),
    }
}

/// The active time of the open step: the time it has run, without the time it waited for
/// the owner. The clock runs while the run works. While the run waits for the owner it stops
/// at the start of the wait. In every other state it stops at the last event, so a stalled run
/// does not seem to move.
pub fn step_elapsed(state: State, times: &Times, now: u64) -> u64 {
    if times.step_since == 0 {
        return 0;
    }
    let end = match state {
        State::Working => now,
        State::Waiting => times.waiting_since.unwrap_or(now).min(now),
        _ => times.last_event,
    };
    end.saturating_sub(times.step_since)
        .saturating_sub(times.step_owner_wait)
}

/// The estimated part of the open step that is done, in thousandths, after `elapsed`
/// milliseconds of active time. `typical` is the expected active time of the step, else
/// [`STEP_TYPICAL`]. The part rises in a straight line to nine tenths at the typical time. After
/// that it moves on towards a whole, `900 + 99 × (elapsed − typical) / elapsed`, and stays
/// below a whole until the step closes.
pub fn step_part(elapsed: u64, typical: Option<u64>) -> u16 {
    let typical = u128::from(typical.filter(|ms| *ms > 0).unwrap_or(STEP_TYPICAL));
    let elapsed = u128::from(elapsed);
    let part = if elapsed <= typical {
        elapsed * PART_AT_TYPICAL / typical
    } else {
        PART_AT_TYPICAL + (999 - PART_AT_TYPICAL) * (elapsed - typical) / elapsed
    };
    u16::try_from(part.min(999)).unwrap_or(999)
}

/// The weight of each step of the schedule `steps` in the progress of a run: its typical active
/// time, else [`STEP_TYPICAL`], and at least [`STEP_LEAST`]. A step id that occurs earlier in the
/// schedule is a later visit, and takes the typical time of later visits.
pub fn step_weights(steps: &[String], typical: &crate::typical_times::Typical) -> Vec<u64> {
    steps
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let later = steps[..index].contains(id);
            typical
                .of(id, later)
                .unwrap_or(STEP_TYPICAL)
                .max(STEP_LEAST)
        })
        .collect()
}

/// The expected active time of the open step while its `done` check runs: the time before the
/// check plus the time the check has left. The time left is the pace of the mutants when the
/// mutation check has one, else the estimate of earlier checks. `None` without either, or when
/// the check is not one of the open step.
fn expected_with_check(row: &Row, elapsed: u64) -> Option<u64> {
    let check = row.running_check.as_ref()?;
    let step = row.step.as_ref()?;
    if check["step"] != step.id.as_str()
        || check
            .get("stepIndex")
            .is_some_and(|index| index.as_u64() != Some(step.index as u64))
    {
        return None;
    }
    let left = check["mutants"]["leftMs"]
        .as_u64()
        .or_else(|| check["estimate"]["leftMs"].as_u64())?;
    Some(elapsed.saturating_add(left))
}

/// The estimated part of the whole run that is done, in thousandths. Each step weighs its
/// typical time (see [`step_weights`]). The completed steps count whole, and the open step
/// counts the part that [`step_part`] gives. `None` when the row has no known open step.
pub fn run_part(row: &Row, typical: &crate::typical_times::Typical, now: u64) -> Option<u16> {
    let step = row.step.as_ref()?;
    if row.steps.is_empty() || step.index >= row.steps.len() {
        return None;
    }
    let weights = step_weights(&row.steps, typical);
    let elapsed = step_elapsed(row.state, &row.times, now);
    let expected = expected_with_check(row, elapsed).or(Some(weights[step.index]));
    let part = u128::from(step_part(elapsed, expected));
    let total: u128 = weights.iter().map(|w| u128::from(*w)).sum();
    let done: u128 = weights[..row.progress.done.min(step.index)]
        .iter()
        .map(|w| u128::from(*w))
        .sum();
    let open = u128::from(weights[step.index]);
    let whole = (done * 1000 + open * part) / total;
    u16::try_from(whole.min(999)).ok()
}

/// The typical times of the repository's steps (see [`crate::typical_times`]). A repository
/// whose logs cannot be read has none. The live view collects every few seconds, so the times
/// are kept for [`STEP_TIMES_KEPT`].
fn step_times(common_dir: &Path, now: u64) -> crate::typical_times::Typical {
    type Kept = BTreeMap<PathBuf, (u64, crate::typical_times::Typical)>;
    static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(BTreeMap::new());
    let mut kept = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, times)) = kept.get(common_dir)
        && *at <= now
        && now - *at < STEP_TIMES_KEPT
    {
        return times.clone();
    }
    let times = crate::typical_times::Typical::read(common_dir);
    kept.insert(common_dir.to_path_buf(), (now, times.clone()));
    times
}

fn state_file_is_old(dir: &Path, now: u64) -> bool {
    std::fs::metadata(dir.join("state.json"))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|time| {
            u128::from(now).saturating_sub(time.as_millis()) >= u128::from(DONE_AFTER)
        })
}

pub(crate) fn row(
    repo: &Repository,
    dir: &Path,
    st: &RunState,
    worktrees: &[(PathBuf, Option<String>)],
    now: u64,
    follow_sessions: bool,
) -> Option<Row> {
    let entries: Vec<Value> = state::read_log_tail(dir)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let facts = derive::LogFacts::from_entries(st, &entries);
    let mut state = derive::classify(st, &facts, now)?;
    // A `done` check writes no log entry until it ends, so a long check would look idle.
    let running_check = (st.status == RunStatus::Open && crate::done_running::lock_busy(dir))
        .then(|| crate::done_running::running_check(dir, now))
        .flatten();
    if running_check.is_some() {
        state = state.active();
    }
    let steps = state::step_ids(dir).unwrap_or_default();
    let index = if state == State::Done {
        steps.len().checked_sub(1)
    } else {
        Some(st.open)
    };
    let step = index.and_then(|index| {
        steps.get(index).map(|id| Step {
            index,
            label: adlc_signals::steps::phase_label(id).unwrap_or_else(|| "P?".into()),
            id: id.clone(),
        })
    });
    let total = steps.len();
    let done = if state == State::Done {
        total
    } else {
        st.open.min(total)
    };
    let folder = st
        .branch
        .as_ref()
        .and_then(|b| {
            worktrees
                .iter()
                .find(|(_, branch)| branch.as_ref() == Some(b))
        })
        .map(|(p, _)| p.clone());
    let mut open_session = st.session.clone();
    let mut seen = BTreeSet::from([open_session.clone()]);
    // A caller that does not show the open session skips the session files.
    let depth = if follow_sessions {
        adlc_paths::decide::MAX_SESSION_DEPTH
    } else {
        0
    };
    for _ in 0..depth {
        let Some(parent) = state::parent_of(&repo.common_dir, &open_session) else {
            break;
        };
        if !seen.insert(parent.clone()) {
            break;
        }
        open_session = parent;
    }
    if open_session == "cli" {
        let fallback = st
            .root_session
            .as_deref()
            .filter(|id| *id != "cli" && opencode::plain_id(id))
            .or_else(|| {
                st.start_session
                    .as_deref()
                    .filter(|id| *id != "cli" && opencode::plain_id(id))
            });
        if let Some(id) = fallback {
            open_session = id.to_owned();
        }
    }
    let claude = match st.harness_name.as_deref() {
        Some(crate::claude_code::HARNESS) => true,
        Some(_) => false,
        None => crate::claude_code::started_by_claude_code(&repo.common_dir, &st.session),
    };
    let leader = if follow_sessions {
        state::leader_checked(&repo.common_dir, &open_session)
            .ok()
            .flatten()
            .or_else(|| {
                state::leader_checked(&repo.common_dir, &st.session)
                    .ok()
                    .flatten()
            })
            .filter(|id| !id.is_empty() && id != &open_session)
    } else {
        None
    };
    let mut session = Session {
        holder: st.session.clone(),
        open: open_session.clone(),
        leader,
        ..Session::default()
    };
    if !claude {
        if let Some(root) = st.root_session.as_deref()
            && !root.is_empty()
            && !session.watch.iter().any(|id| id == root)
        {
            session.watch.push(root.to_owned());
        }
        let children = crate::dispatch_state::snapshot(dir)
            .and_then(|record| record.child)
            .into_iter()
            .chain(st.builder.clone())
            .chain(st.planner.clone());
        for id in seen.into_iter().chain(children) {
            if id != open_session && !id.is_empty() && !session.watch.contains(&id) {
                session.watch.push(id);
            }
        }
    }
    let mut remote = false;
    if claude {
        // A subagent's child session belongs to the Claude Code session that runs it.
        open_session = claude_code::session(&open_session).to_string();
        session.open = open_session.clone();
        if follow_sessions {
            let info = claude_code::load(&repo.common_dir, &open_session, now);
            remote = info.remote;
            session.gone = info.gone;
            session.busy = info.busy;
            if info.busy == Some(true) {
                state = state.active();
            }
            session.title = info.summary.title;
            session.tokens = info.summary.tokens;
        }
    }
    // A Claude Code cloud session runs in a container that this computer cannot open.
    let open = folder
        .as_ref()
        .filter(|_| !open_session.is_empty() && !remote)
        .filter(|_| !claude || claude_code::plain(&open_session))
        .map(|cwd| Open {
            command: if claude {
                vec![
                    claude_code::PROGRAM.into(),
                    claude_code::RESUME_FLAG.into(),
                    open_session.clone(),
                ]
            } else {
                vec!["opencode".into(), "--session".into(), open_session.clone()]
            },
            cwd: cwd.clone(),
        });
    let health = derive::health(st, state, step.as_ref().map(|step| step.id.as_str()));
    Some(Row {
        eval: st.eval,
        n: 0,
        group: state.group(),
        state,
        repo: repo.name.clone(),
        common_dir: repo.common_dir.clone(),
        run: st.run.clone(),
        branch: st.branch.clone(),
        request: st.request.clone(),
        status: st.status,
        waiting_for: st.waiting_for,
        steps,
        step,
        progress: Progress { done, total },
        times: Times {
            started: facts.started,
            last_event: facts.last_event,
            step_since: facts.step_since,
            step_owner_wait: facts.step_owner_wait,
            waiting_since: (state == State::Waiting)
                .then_some(facts.waiting_since)
                .flatten(),
            finished: (state == State::Done).then_some(facts.finished.unwrap_or(facts.started)),
            stopped: (state == State::Stopped).then(|| st.stopped_at.unwrap_or(facts.last_event)),
        },
        questions: st
            .questions
            .iter()
            .map(|q| Question {
                id: q.id.clone(),
                text: q.text.clone(),
            })
            .collect(),
        handover: st
            .questions
            .iter()
            .find(|q| q.id.starts_with("handover-"))
            .map(|q| q.text.clone()),
        away_answers: crate::away::answers(st),
        plan_review: (!st.eval)
            .then(|| crate::team_review::stored(dir))
            .flatten(),
        running_check,
        mutant_leftover: crate::mutant_leftover::status_in(worktrees, st, dir),
        harness: Some(if claude {
            crate::claude_code::HARNESS
        } else {
            "opencode"
        }),
        session,
        folder,
        open,
        branch_url: None,
        pull_request: st
            .pull_request
            .clone()
            .or_else(|| state::PullRequestRef::read(dir))
            .or_else(|| {
                crate::pull_request_step::opened_draft(dir).map(|pull| state::PullRequestRef {
                    url: pull.url,
                    number: pull.number,
                })
            }),
        base: crate::signals::load(dir)
            .ok()
            .flatten()
            .and_then(|signals| signals.base),
        head_sha: st.branch_pushed.clone(),
        run_part: None,
        placeholder: None,
        health,
    })
}

fn unreadable(repo: &Repository, run: String) -> Row {
    Row {
        eval: false,
        n: 0,
        group: "stalled-failed",
        state: State::Failed,
        repo: repo.name.clone(),
        common_dir: repo.common_dir.clone(),
        run,
        branch: None,
        request: "(state unreadable)".into(),
        status: RunStatus::Open,
        waiting_for: WaitingFor::Agent,
        steps: vec![],
        step: None,
        progress: Progress { done: 0, total: 0 },
        times: Times {
            started: 0,
            last_event: 0,
            step_since: 0,
            step_owner_wait: 0,
            waiting_since: None,
            finished: None,
            stopped: None,
        },
        questions: vec![],
        away_answers: vec![],
        plan_review: None,
        running_check: None,
        mutant_leftover: None,
        handover: None,
        harness: None,
        session: Session::default(),
        folder: None,
        open: None,
        branch_url: None,
        pull_request: None,
        base: None,
        head_sha: None,
        run_part: None,
        placeholder: None,
        health: Health::Error,
    }
}

/// The `owner/name` of the repository's origin when it is on GitHub.
fn github_slug(common: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(common)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    crate::pull_request_step::repository_from_origin(std::str::from_utf8(&out.stdout).ok()?.trim())
}

/// The GitHub page of `branch` in the repository `slug`. Every byte other than unreserved
/// characters and `/` is percent-encoded.
pub fn branch_url(slug: &str, branch: &str) -> String {
    let mut url = format!("https://github.com/{slug}/tree/");
    for byte in branch.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

pub(crate) fn worktrees(common: &Path) -> Vec<(PathBuf, Option<String>)> {
    let Ok(out) = Command::new("git")
        .arg("--git-dir")
        .arg(common)
        .args(["worktree", "list", "--porcelain", "-z"])
        .output()
    else {
        return vec![];
    };
    if !out.status.success() {
        return vec![];
    }
    let mut result = Vec::new();
    for field in out.stdout.split(|b| *b == 0) {
        let field = String::from_utf8_lossy(field);
        if let Some(path) = field.strip_prefix("worktree ") {
            result.push((crate::git::native_path(path), None));
        }
        if let Some(branch) = field.strip_prefix("branch refs/heads/")
            && let Some((_, b)) = result.last_mut()
        {
            *b = Some(branch.to_owned());
        }
    }
    result
}

/// Fill `session.gone` and `session.busy` of OpenCode runs when a compatible OpenCode server
/// runs; otherwise leave them null. Claude Code runs get them from their own files.
pub fn enrich_from_opencode(view: &mut Dashboard) {
    let ids = opencode::session_ids(&view.runs);
    if let Some(infos) = opencode::load(&ids, &opencode::watched_ids(&view.runs, &ids)) {
        opencode::apply(&mut view.runs, &infos);
    }
}

/// Git for a delete action on the shared git folder `common`.
fn delete_git(common: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(common)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    command
}

fn delete_git_error(output: &std::process::Output, what: &str) -> Refusal {
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let detail = if detail.is_empty() {
        "git failed".into()
    } else {
        detail
    };
    Refusal::new(
        "delete-run",
        format!("Could not {what}: {detail}."),
        "Fix the worktree or branch, then press d again.",
    )
}

fn delete_command_error(action: &str, error: std::io::Error) -> Refusal {
    Refusal::new(
        "delete-run",
        format!("Could not {action}: {error}."),
        "Check git and the folder permissions, then press d again.",
    )
}

fn remove_run_state(row: &Row) -> Result<(), Refusal> {
    let dir = state::run_dir(&row.common_dir, &row.run);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            return Err(Refusal::new(
                "delete-run",
                format!(
                    "{} is not a real folder, so it was not removed.",
                    dir.display()
                ),
                "Inspect that path by hand, then remove the run folder.",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(delete_command_error(
                &format!("read {}", dir.display()),
                error,
            ));
        }
    }
    let lock = state::archive_lock(&dir)?;
    drop(lock);
    std::fs::remove_dir_all(&dir)
        .map_err(|error| delete_command_error(&format!("remove {}", dir.display()), error))
}

/// Delete one run for the live view's `d` key: its worktree, its local branch and its state
/// folder. The live view stops an open run before it calls this.
pub fn delete_run(row: &Row) -> Result<(), Refusal> {
    let common = &row.common_dir;
    let main = worktrees(common).into_iter().next().map(|(path, _)| path);
    let main_checkout = row.folder.as_deref().is_some_and(|folder| {
        main.as_deref()
            .and_then(|main| Some((folder.canonicalize().ok()?, main.canonicalize().ok()?)))
            .is_some_and(|(folder, main)| folder == main)
    });
    if let Some(folder) = row.folder.as_deref().filter(|_| !main_checkout) {
        if folder.exists() {
            let output = delete_git(common)
                .args(["worktree", "remove", "--force"])
                .arg(folder)
                .output()
                .map_err(|error| delete_command_error("run git worktree remove", error))?;
            if !output.status.success() {
                return Err(delete_git_error(&output, "remove the run worktree"));
            }
            if let Some(parent) = folder.parent()
                && parent
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(".worktrees"))
            {
                let _ = std::fs::remove_dir(parent);
            }
        } else {
            // The worktree folder is already gone. Drop any stale admin record.
            let _ = delete_git(common).args(["worktree", "prune"]).output();
        }
    }
    if !main_checkout
        && let Some(branch) = row.branch.as_deref()
        && !branch.is_empty()
    {
        let reference = format!("refs/heads/{branch}");
        let check = delete_git(common)
            .args(["rev-parse", "--verify", "--quiet", &reference])
            .output()
            .map_err(|error| delete_command_error("run git rev-parse", error))?;
        if check.status.success() {
            let output = delete_git(common)
                .args(["branch", "-D", "--", branch])
                .output()
                .map_err(|error| delete_command_error("run git branch", error))?;
            if !output.status.success() {
                return Err(delete_git_error(&output, "delete the local branch"));
            }
        }
    }
    remove_run_state(row)
}

/// A deterministic, unstyled 80-column table for embedded callers.
pub fn plain(view: &Dashboard) -> String {
    render::table(
        view,
        80,
        render::Style {
            color: false,
            bold: false,
            emoji: true,
            cursor_moves: false,
        },
    )
}
