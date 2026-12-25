//! Remote decisions (contract §7.1, "Act on a run from another machine", and §7.2,
//! "Remote decisions"). The owner signs a decision on their own machine with a key that
//! the run base lists in `humanGates.grantKeys`, and pushes it to origin. The agent's core
//! fetches it at `next`, `done` and `status`, checks it and acts once. A decision approves
//! a plan, stops or archives a run, reopens a finished run for a feedback round, answers
//! one open handover question at one generation, or installs one release executable, named
//! by its SHA-256, as the core of the run's machine.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use adlc_signals::remote::{self, Action, Decision, Expected, Record, Refused};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

#[cfg(test)]
thread_local! {
    static BEFORE_VIEW_DECISION_LOCK: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn before_view_decision_lock(f: impl FnOnce() + 'static) {
    BEFORE_VIEW_DECISION_LOCK.with(|slot| *slot.borrow_mut() = Some(Box::new(f)));
}

/// The file in the run folder that lists every decision ref the core checked.
const FILE: &str = "remote.json";

/// The file in the run folder that holds the generation of each open handover question
/// that a remote answer can answer.
const QUESTIONS_FILE: &str = "remote-questions.json";

/// The file in the run folder that holds the signed issue time of the last update-core
/// that the run applied.
const UPDATE_FILE: &str = "remote-update.json";

/// The `issued` of the last update-core that the run applied. An unreadable file is an
/// error, so a damaged record never lets an older decision act.
fn last_update(dir: &Path) -> Result<Option<String>, String> {
    let path = dir.join(UPDATE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Cannot read {UPDATE_FILE}: {error}. Check the run folder."
            ));
        }
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| value["issued"].as_str().map(str::to_owned))
        .filter(|issued| remote::seconds(issued).is_some())
        .map(Some)
        .ok_or_else(|| format!("{UPDATE_FILE} is not readable. Check the run folder."))
}

/// How long a new decision holds.
const LIFETIME_SECONDS: u64 = 24 * 60 * 60;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    entries: Vec<SeenEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeenEntry {
    /// The last part of the decision's ref name.
    name: String,
    /// The commit that the ref named. Older records have none: they name the ref by its
    /// name only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    /// The decision id, when the ref held a readable decision file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// `applied`, or the refusal code.
    outcome: String,
}

impl Seen {
    /// The checked refs. Only a missing file is empty: an unreadable or invalid record
    /// refuses, so a damaged record never lets a used decision act again, and the core
    /// never rewrites it.
    fn load(dir: &Path) -> Result<Self, Refusal> {
        let unreadable = |cause: String| {
            Refusal::new(
                "state-io",
                format!(
                    "Cannot read {FILE} in the run folder: {cause}, so no remote decision was checked."
                ),
                format!(
                    "Restore {FILE} from a backup of the run folder, or stop the run and start a new one."
                ),
            )
        };
        let bytes = match std::fs::read(dir.join(FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(unreadable(error.to_string())),
        };
        serde_json::from_slice(&bytes).map_err(|_| unreadable("it is not a valid record".into()))
    }

    /// Whether the record names the listed ref: its name and commit, or its name alone
    /// in an older record.
    fn has_ref(&self, listed: &adlc_evidence::ListedDecision) -> bool {
        self.entries.iter().any(|entry| {
            entry.name == listed.name
                && entry
                    .commit
                    .as_deref()
                    .is_none_or(|commit| commit == listed.oid)
        })
    }

    fn has_id(&self, id: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id.as_deref() == Some(id))
    }

    fn add(dir: &Path, entry: SeenEntry) -> Result<(), Refusal> {
        let mut seen = Self::load(dir)?;
        seen.entries.push(entry);
        let bytes = serde_json::to_vec(&seen).expect("remote decisions");
        adlc_evidence::write_atomic(&dir.join(FILE), &bytes).map_err(|_| {
            Refusal::new(
                "state-io",
                "Cannot record the checked remote decision.",
                "Make the run folder writable, then call next.",
            )
        })
    }
}

/// The generations of the open handover questions. An entry names one instance of a
/// question: its id and the number of answers that the run held for that id when the
/// question was shown. The core draws the generation at random, so no one can know it
/// before the question opens.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Generations {
    entries: Vec<GenerationEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationEntry {
    question: String,
    answers: usize,
    generation: String,
}

impl Generations {
    fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(QUESTIONS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) -> std::io::Result<()> {
        state::save_json_atomic(dir, QUESTIONS_FILE, self)
    }

    fn find(&self, question: &str, answers: usize) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.question == question && entry.answers == answers)
            .map(|entry| entry.generation.as_str())
    }
}

/// The number of answers that the run holds for `question`.
fn answers_for(st: &RunState, question: &str) -> usize {
    st.answers
        .iter()
        .filter(|answer| answer.question == question)
        .count()
}

/// The open questions that a remote answer can answer: handovers that offer `retry` or
/// `stop`, with no away answer for their id. An away answer would make the `answer`
/// path replace it instead of answering the open question.
fn answerable(st: &RunState) -> Vec<&state::Question> {
    st.questions
        .iter()
        .filter(|question| {
            remote::handover_question(&question.id)
                && offered(question).next().is_some()
                && !st.answers.iter().any(|answer| {
                    answer.question == question.id && answer.by != state::AnswerBy::Owner
                })
        })
        .collect()
}

/// The remote answers that `question` offers, in the order of [`remote::ANSWERS`].
fn offered(question: &state::Question) -> impl Iterator<Item = &'static str> + '_ {
    remote::ANSWERS.into_iter().filter(|answer| {
        question
            .options
            .iter()
            .any(|option| option.trim().eq_ignore_ascii_case(answer))
    })
}

/// The generation of the open question `id`, as the core showed it. `None` when the
/// question cannot take a remote answer or the core has not shown it.
fn current_generation(dir: &Path, st: &RunState, id: &str) -> Option<String> {
    if !answerable(st).iter().any(|question| question.id == id) {
        return None;
    }
    Generations::load(dir)
        .find(id, answers_for(st, id))
        .map(str::to_owned)
}

/// Drops the generations of question instances that are not open in `st`. Runs at each
/// save of the run state, so a question that closes without an answer and opens again
/// later gets a new generation. Never draws a generation.
pub(crate) fn prune(dir: &Path, st: &RunState) {
    let Ok(bytes) = std::fs::read(dir.join(QUESTIONS_FILE)) else {
        return;
    };
    let saved: Generations = serde_json::from_slice(&bytes).unwrap_or_default();
    let open: Vec<(String, usize)> = if st.status == RunStatus::Open {
        answerable(st)
            .into_iter()
            .map(|question| (question.id.clone(), answers_for(st, &question.id)))
            .collect()
    } else {
        Vec::new()
    };
    let kept = Generations {
        entries: saved
            .entries
            .iter()
            .filter(|entry| {
                open.iter()
                    .any(|(id, answers)| *id == entry.question && *answers == entry.answers)
            })
            .cloned()
            .collect(),
    };
    if kept.entries != saved.entries && kept.save(dir).is_err() {
        // A generation that cannot be dropped must not bind: remove the file.
        let _ = std::fs::remove_file(dir.join(QUESTIONS_FILE));
    }
}

/// The generation of each question that a remote answer can answer now. Draws one for
/// a question that has none and drops the entries of questions that are not open, so a
/// question that opens again gets a new generation. `None` when the file cannot be
/// written or no random bytes can be read: then the packet offers no remote answer.
fn generations(dir: &Path, st: &RunState) -> Option<Vec<(state::Question, String)>> {
    let open: Vec<(state::Question, usize)> = answerable(st)
        .into_iter()
        .map(|question| (question.clone(), answers_for(st, &question.id)))
        .collect();
    let saved = Generations::load(dir);
    let mut next = Generations::default();
    let mut shown = Vec::with_capacity(open.len());
    for (question, answers) in open {
        let generation = match saved.find(&question.id, answers) {
            Some(generation) => generation.to_owned(),
            None => {
                let random = crate::forward::random().ok()?;
                random[..6].iter().map(|b| format!("{b:02x}")).collect()
            }
        };
        next.entries.push(GenerationEntry {
            question: question.id.clone(),
            answers,
            generation: generation.clone(),
        });
        shown.push((question, generation));
    }
    if next.entries != saved.entries {
        next.save(dir).ok()?;
    }
    Some(shown)
}

thread_local! {
    static NOTICES: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    /// The result of the core install that the decision being applied made.
    static INSTALL: RefCell<Option<Value>> = const { RefCell::new(None) };
}

/// The outcomes of the decisions that this request checked, for its reply.
pub(crate) fn take_notices() -> Vec<Value> {
    NOTICES.with(|notices| std::mem::take(&mut *notices.borrow_mut()))
}

fn notice(value: Value) {
    NOTICES.with(|notices| notices.borrow_mut().push(value));
}

/// Fetches the run's unseen decisions from origin, checks each against the run base's
/// keys and the run, and acts on those that hold. Returns true when a decision archived
/// the run. Network and read failures add a notice and change nothing.
pub(crate) fn pickup(
    engine: &crate::engine::Engine,
    repo: &Repo,
    st: &RunState,
) -> Result<bool, Refusal> {
    pickup_with(engine, repo, st, &crate::reopen::github_snapshot)
}

/// [`pickup`], with a reopen's pull request feedback read from `snapshot`.
pub(crate) fn pickup_with(
    engine: &crate::engine::Engine,
    repo: &Repo,
    st: &RunState,
    snapshot: crate::reopen::Snapshot<'_>,
) -> Result<bool, Refusal> {
    // A finished run waits for the owner's archive or feedback round.
    let waits = match st.status {
        // A run whose routes changed waits for the owner's re-pin.
        RunStatus::Open => {
            st.waiting_for == state::WaitingFor::Owner || crate::repin::pending(st).is_some()
        }
        RunStatus::Stopped | RunStatus::Finished => true,
    };
    if st.eval
        || !waits
        || chat_approval(st)
        || !crate::publication::has_origin(repo).unwrap_or(false)
    {
        return Ok(false);
    }
    let listed = match adlc_evidence::list_remote_decisions(&repo.top, &st.run) {
        Ok(Some(listed)) => listed,
        // Origin is out of reach: the run goes on, and the next call tries again.
        Ok(None) | Err(_) => return Ok(false),
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let seen = match Seen::load(&dir) {
        Ok(seen) => seen,
        Err(error) => {
            notice(
                json!({"outcome":error.code,"reason":format!("{} {}", error.message, error.next)}),
            );
            return Ok(false);
        }
    };
    let mut unseen: Vec<_> = listed
        .into_iter()
        .filter(|decision| !seen.has_ref(decision))
        .collect();
    // Newest first by name; a name sorts by its time. Both namespaces may list one name.
    // The same commit counts once; different commits are checked apart, so a ref in one
    // namespace cannot hide the other.
    unseen.sort_by(|a, b| b.name.cmp(&a.name).then_with(|| a.oid.cmp(&b.oid)));
    unseen.dedup_by(|a, b| a.name == b.name && a.oid == b.oid);
    unseen.truncate(remote::MAX_UNSEEN);
    if unseen.is_empty() {
        return Ok(false);
    }
    // Fetch changes local decision refs. A read request must not start that write while a
    // done holds the run. Hold the nonblocking run lock through the fetch only.
    let fetch_lock = if state::nonblocking_run_locks() {
        Some(state::try_lock(&dir)?)
    } else {
        None
    };
    match adlc_evidence::fetch_remote_decisions(&repo.top, &st.run, &unseen) {
        Ok(true) => {}
        Ok(false) | Err(_) => return Ok(false),
    }
    drop(fetch_lock);
    for listed in unseen {
        #[cfg(test)]
        if state::nonblocking_run_locks() {
            BEFORE_VIEW_DECISION_LOCK.with(|slot| {
                if let Some(f) = slot.borrow_mut().take() {
                    f();
                }
            });
        }
        // One time for the decision's checks, the statement it signs and the log.
        let at = adlc_evidence::timestamp();
        // Validate against a stable run. A nested action borrows this guard. Only archive
        // releases it before moving the run folder, then takes its own nonblocking lock.
        let mut guard = if state::nonblocking_run_locks() {
            Some(state::try_lock(&dir)?)
        } else {
            None
        };
        let token = guard
            .as_ref()
            .map(|lock| state::borrow_run_lock(&dir, lock));
        let (id, result) = if let Some(token) = token {
            state::with_borrowed_run_lock(token, || {
                check_one(engine, repo, &st.run, &listed, snapshot, &at, &mut guard)
            })
        } else {
            check_one(engine, repo, &st.run, &listed, snapshot, &at, &mut guard)
        };
        if state::nonblocking_run_locks()
            && let Err((code, reason)) = &result
            && matches!(*code, "run-busy" | "state-io")
        {
            return Err(Refusal::new(
                code,
                reason.clone(),
                "Wait for the running operation or repair the run state, then retry status or next.",
            ));
        }
        let (action, outcome, reason, archived) = match &result {
            Ok((action, archived)) => (Some(*action), "applied", None, *archived),
            Err((code, reason)) => (None, *code, Some(reason.clone()), false),
        };
        // Archive released our validation guard. Do not record a refusal or mark a decision
        // seen while another done has since taken the run.
        if !archived && state::nonblocking_run_locks() && guard.is_none() {
            guard = Some(state::try_lock(&dir)?);
        }
        let _guard = guard;
        let event = json!({
            "ts": crate::engine::now_millis(),
            "event": "remote-decision",
            "name": listed.name,
            "at": at,
            "decision": id,
            "action": action.map(Action::as_str),
            "outcome": outcome,
            "reason": reason,
        });
        let mut entry = json!({"decision": id, "ref": listed.remote_ref, "action": action.map(Action::as_str), "outcome": outcome, "reason": reason});
        if let Some(install) = INSTALL.with(|install| install.borrow_mut().take()) {
            entry["install"] = install;
        }
        notice(entry);
        if archived {
            // The run folder moved; the archive log holds the decision.
            return Ok(true);
        }
        let _ = state::append_log(&dir, &event);
        // A decision from a machine whose clock runs ahead holds later: check it again.
        if outcome == Refused::NotYet.as_str() {
            continue;
        }
        if let Err(error) = Seen::add(
            &dir,
            SeenEntry {
                name: listed.name.clone(),
                commit: Some(listed.oid.clone()),
                id: id.clone(),
                outcome: outcome.into(),
            },
        ) {
            notice(
                json!({"outcome":"unrecorded","reason":format!("{} {}", error.message, error.next)}),
            );
        }
    }
    Ok(false)
}

/// Whether the run's harness lets the owner approve in the chat. Such a run does not
/// read remote decisions.
pub(crate) fn chat_approval(st: &RunState) -> bool {
    ["approvalPage", "approvalPrompt"]
        .iter()
        .any(|name| st.capabilities.get(*name) == Some(&true))
}

type Checked = Result<(Action, bool), (&'static str, String)>;

/// Checks one fetched decision and acts on it. Returns its id when the ref held a
/// readable decision file.
fn check_one(
    engine: &crate::engine::Engine,
    repo: &Repo,
    run: &str,
    listed: &adlc_evidence::ListedDecision,
    snapshot: crate::reopen::Snapshot<'_>,
    at: &str,
    guard: &mut Option<state::RunLock>,
) -> (Option<String>, Checked) {
    let invalid = |reason: String| Err((Refused::Invalid.as_str(), reason));
    if !adlc_evidence::valid_remote_decision_name(&listed.name) {
        return (
            None,
            invalid(
                "The decision ref name is not <time>-remote-<12 hex>. Sign the decision again with adlc-next and --remote."
                    .into(),
            ),
        );
    }
    let local = match listed
        .local_ref(run)
        .and_then(|reference| adlc_evidence::resolve_ref(&repo.top, &reference))
    {
        Ok(Some(commit)) => commit,
        _ => return (None, invalid("The decision was not fetched.".into())),
    };
    let (bytes, signature) = match adlc_evidence::read_remote_decision(&repo.top, &local) {
        Ok(files) => files,
        Err(reason) => return (None, invalid(reason)),
    };
    let id = remote::id(&bytes);
    let dir = state::run_dir(&repo.common_dir, run);
    let seen = match Seen::load(&dir) {
        Ok(seen) => seen,
        Err(error) => {
            return (
                Some(id),
                Err((error.code, format!("{} {}", error.message, error.next))),
            );
        }
    };
    if seen.has_id(&id) {
        return (
            Some(id),
            Err((
                Refused::Used.as_str(),
                "The run already checked this decision. Sign a new decision.".into(),
            )),
        );
    }
    let name_id = listed.name.rsplit_once("-remote-").map(|(_, hex)| hex);
    if name_id != id.strip_prefix("remote-") {
        return (
            Some(id),
            invalid(
                "The decision ref name does not name its decision. Sign the decision again.".into(),
            ),
        );
    }
    let result = apply(
        engine, repo, run, &id, &bytes, &signature, snapshot, at, guard,
    );
    (Some(id), result)
}

/// The decision file and its signature as the `remote-decision` record.
fn record(id: &str, bytes: &[u8], signature: &[u8]) -> Result<Record, (&'static str, String)> {
    Ok(Record {
        schema: remote::RECORD_SCHEMA.into(),
        id: id.into(),
        decision: String::from_utf8_lossy(bytes).into_owned(),
        signature: String::from_utf8(signature.to_vec()).map_err(|_| {
            (
                Refused::Invalid.as_str(),
                "The decision's signature is not text. Sign the decision again.".to_string(),
            )
        })?,
    })
}

#[allow(clippy::too_many_arguments)]
fn apply(
    engine: &crate::engine::Engine,
    repo: &Repo,
    run: &str,
    id: &str,
    bytes: &[u8],
    signature: &[u8],
    snapshot: crate::reopen::Snapshot<'_>,
    at: &str,
    guard: &mut Option<state::RunLock>,
) -> Checked {
    let table = &engine.table;
    let refused = |why: Refused, reason: String| Err((why.as_str(), reason));
    let decision = match Decision::parse(bytes) {
        Ok(decision) => decision,
        Err(reason) => return refused(Refused::Invalid, reason),
    };
    // A countersignature is for the gate. The run never acts on it, wherever its ref is
    // (contract §10, "Owner countersignature").
    if decision.action == Action::Countersign {
        return refused(
            Refused::Action,
            "A countersignature is for the pull request gate, and the run does not act on it. The owner pushes it with adlc-next countersign --remote, which writes the ref that the gate reads.".into(),
        );
    }
    let st = match state::load(&repo.common_dir, run) {
        Ok(st) => st,
        Err(error) => return Err((error.code, format!("{} {}", error.message, error.next))),
    };
    let keys = match crate::grant::base_table(repo, &st) {
        Ok(keys) => keys,
        Err(reason) => return refused(Refused::Key, reason),
    };
    let repository = crate::grant::repository(repo);
    let mut expected = Expected {
        repository: repository.as_deref(),
        run,
        action: decision.action,
        question: None,
        plan: None,
        checks: None,
        signals: None,
        commit: None,
        round: None,
        items: None,
        generation: None,
        answers: None,
        options: None,
        at,
    };
    let dir = state::run_dir(&repo.common_dir, run);
    let (open, plan, checks, approved, certified, reopen_question, generation, options);
    if decision.action == Action::Answer {
        // Only an open question that a remote answer can answer, at the generation that
        // the core showed, binds. Anything else leaves the question or generation unknown,
        // which refuses.
        let target = (st.status == RunStatus::Open)
            .then(|| {
                answerable(&st)
                    .into_iter()
                    .find(|question| question.id == decision.question)
            })
            .flatten();
        generation = target.and_then(|question| current_generation(&dir, &st, &question.id));
        options = target.map(|question| question.options.clone());
        expected.question = target.map(|question| question.id.as_str());
        expected.generation = generation.as_deref();
        expected.answers = target.map(|question| answers_for(&st, &question.id) as u64);
        expected.options = options.as_deref();
    }
    if decision.action == Action::Reopen {
        // Without a certificate at the chain's tip, no reopen binds: the commit differs.
        certified = crate::reopen::certified(&repo.top, run)
            .map_or_else(|_| ("(no certificate)".to_string(), 0), |(c, n)| (c, n + 1));
        reopen_question =
            remote::reopen_question(&certified.0).unwrap_or_else(|| "(no certificate)".to_string());
        expected.commit = Some(&certified.0);
        expected.round = Some(certified.1);
        expected.question = Some(&reopen_question);
    }
    if decision.action == Action::Approve {
        open = st
            .questions
            .iter()
            .find(|question| question.id.starts_with("approval-"))
            .map_or_else(|| "(no open plan approval)".to_string(), |q| q.id.clone());
        let plan_files = crate::planning::checked_plan(&repo.top, run);
        (plan, checks, approved) = match plan_files {
            Ok(files) => {
                let covered = adlc_ticket::approval::covered_ticket(&files.spec, &files.ticket);
                (
                    covered.hash(),
                    adlc_ticket::approval::checks_hash(&files.spec),
                    // The signals that the approval statement would record.
                    crate::planning::approved_signals(&repo.top, run, &covered),
                )
            }
            Err(error) => {
                return refused(Refused::Plan, format!("{} {}", error.message, error.next));
            }
        };
        expected.question = Some(&open);
        expected.plan = Some(&plan);
        expected.checks = Some(&checks);
        expected.signals = Some(&approved);
    }
    let repin_offer = (decision.action == Action::Repin)
        .then(|| crate::repin::pending(&st).map(|(pending, _)| pending.question.clone()))
        .flatten();
    if decision.action == Action::Repin {
        expected.question = repin_offer.as_deref();
    }
    let checked = if decision.action == Action::UpdateCore {
        // An update-core binds only to the release target of this machine.
        match crate::update::platform() {
            Some(target) => remote::check_update(
                &repo.top,
                &keys.grant_key_values,
                bytes,
                signature,
                &expected,
                target,
            ),
            None => Err((
                Refused::Target,
                "No release download exists for this kind of computer, so no update-core decision holds here.".into(),
            )),
        }
    } else {
        remote::check(
            &repo.top,
            &keys.grant_key_values,
            bytes,
            signature,
            &expected,
        )
    };
    if let Err((why, reason)) = checked {
        return refused(why, reason);
    }
    // The owner read the plan on the run base of that time. A rebase moves the base, so an
    // approval signed before the last move does not cover the plan on the newer base.
    if decision.action == Action::Approve && signed_before_rebase(&st, &decision.issued) {
        return refused(
            Refused::Plan,
            "The owner signed this approval before the run moved onto a newer base. Sign a new approval for the plan on that base.".into(),
        );
    }
    // Refusals based on the run's current state are decided while the validation guard
    // still holds it. They must not consume a decision against a concurrent done's state.
    if decision.action == Action::Stop && st.status != RunStatus::Open {
        return refused(
            Refused::Action,
            "The run is not open, so there is nothing to stop.".into(),
        );
    }
    if decision.action == Action::Archive && st.status == RunStatus::Open {
        return refused(
            Refused::Action,
            "An open run cannot be archived. Sign a stop first, then an archive.".into(),
        );
    }
    if decision.action == Action::Reopen && st.status != RunStatus::Finished {
        return refused(
            Refused::Action,
            "The run is not finished, so there is no feedback round to open.".into(),
        );
    }
    if decision.action == Action::Approve
        && let Some(key) = &decision.signer
        && crate::run_signer::public_key(repo, run).as_ref() != Some(key)
    {
        return refused(
            Refused::Signer,
            "The decision delegates a signer key that is not this run's signer key, so nothing was signed. Ask the owner to sign a new approval after the agent calls next: on the core's remote-decision page in an OpenCode chat on their own clone, or with adlc-next approve --remote.".into(),
        );
    }
    // Archive owns the lock it moves; holding an outer handle would prevent the move on
    // Windows. Its own nonblocking lock rechecks the run before any archive write.
    if decision.action == Action::Archive {
        drop(guard.take());
    }
    match decision.action {
        Action::Approve => {
            let record = record(id, bytes, signature)?;
            let record = serde_json::to_vec(&record).expect("remote record");
            struct Accept;
            impl crate::approve::Confirm for Accept {
                fn confirm(&mut self, _text: &str, _digest: &str) -> bool {
                    true
                }
            }
            // A signed approval whose push failed is still applied: the run's published
            // refs lag, and the next done publishes it again.
            crate::approve::approve_signed(
                repo,
                run,
                crate::approve::Source::Remote {
                    id,
                    plan: decision.plan.as_deref().unwrap_or_default(),
                    checks: decision.checks.as_deref().unwrap_or_default(),
                    signals: decision.signals.as_deref().unwrap_or_default(),
                    record: &record,
                    at,
                },
                &mut Accept,
            )
            .map(|_| (Action::Approve, false))
            .map_err(|error| (error.code, format!("{} {}", error.message, error.next)))
        }
        Action::Delegate => {
            // The run's certificate records a delegation that holds (contract §9.3,
            // "Delegated run signers"). Here the core checks only that it names the key
            // that signs this run's statements.
            if decision.signer.is_none()
                || crate::run_signer::public_key(repo, run) != decision.signer
            {
                return refused(
                    Refused::Signer,
                    format!(
                        "The decision delegates a signer key that is not this run's signer key. Ask the owner to sign a new delegation with {} after the agent calls next.",
                        crate::run_signer::delegate_command(run)
                    ),
                );
            }
            Ok((Action::Delegate, false))
        }
        Action::Countersign => refused(
            Refused::Action,
            "A countersignature is for the pull request gate, and the run does not act on it."
                .into(),
        ),
        Action::Repin => crate::repin::apply(
            repo,
            run,
            &decision.question,
            decision.routes.as_deref(),
            crate::repin::Route::Remote {
                decision: id,
                addresses: decision.addresses.as_deref().unwrap_or_default(),
            },
        )
        .map(|_| (Action::Repin, false))
        .map_err(|error| (error.code, format!("{} {}", error.message, error.next))),
        Action::Stop => {
            let dir = state::run_dir(&repo.common_dir, run);
            crate::stop::stop_confirmed(
                repo,
                &dir,
                run,
                None,
                crate::stop::StopSource::Signed { decision: id },
            )
            .map(|_| (Action::Stop, false))
            .map_err(|error| (error.code, format!("{} {}", error.message, error.next)))
        }
        Action::Archive => crate::confirm::archive_remote(repo, run, id)
            .map(|_| (Action::Archive, true))
            .map_err(|error| (error.code, format!("{} {}", error.message, error.next))),
        Action::Answer => {
            let question = decision.question.as_str();
            let generation = decision.generation.as_deref().unwrap_or_default();
            let count = decision.answers;
            let answer = decision.answer.as_deref().unwrap_or_default();
            // Under the run lock, the run must still be open, and the same instance of
            // the question must still be open and offer the answer.
            let mut recheck = |now: &RunState| {
                let stale = |message: &str| {
                    Refusal::new(
                        Refused::Generation.as_str(),
                        message,
                        "Call next to see what the run waits for. If it still waits for the owner, ask them to sign a new answer with the command from the packet.",
                    )
                    .for_owner()
                };
                if now.status != RunStatus::Open {
                    return Err(stale("The run is not open any more."));
                }
                let still = answerable(now)
                    .into_iter()
                    .find(|open| open.id == question)
                    .is_some_and(|open| offered(open).any(|offer| offer == answer));
                if !still
                    || count != Some(answers_for(now, question) as u64)
                    || current_generation(&dir, now, question).as_deref() != Some(generation)
                {
                    return Err(stale(
                        "The question changed after the decision was checked.",
                    ));
                }
                Ok(())
            };
            let request = json!({"op":"answer","run":run,"question":question,"source":"remote","decision":id,"generation":generation,"answers":count,"holder":st.session});
            engine
                .remote_answer(repo, run, question, answer, &mut recheck, &request)
                .map(|_| (Action::Answer, false))
                .map_err(|error| (error.code, format!("{} {}", error.message, error.next)))
        }
        Action::Reopen => {
            let record =
                serde_json::to_value(record(id, bytes, signature)?).expect("remote record");
            let items = decision.items.clone().unwrap_or_default();
            crate::reopen::reopen_from(
                repo,
                &st,
                &items,
                table,
                snapshot,
                crate::reopen::Source::Remote {
                    id,
                    // A reopen file always names both; an empty commit or round 0 never binds.
                    commit: decision.commit.as_deref().unwrap_or_default(),
                    round: decision.round.unwrap_or_default(),
                    head: decision.head.as_deref(),
                    record,
                    at,
                },
            )
            .map(|_| (Action::Reopen, false))
            .map_err(|error| (error.code, format!("{} {}", error.message, error.next)))
        }
        Action::UpdateCore => {
            // Parse holds both for an update-core; an empty value never matches a release.
            let tag = decision.tag.as_deref().unwrap_or_default();
            let binary = decision.binary.as_deref().unwrap_or_default();
            // Only an update-core signed after the last one that this run applied acts. So the
            // owner's latest install wins, whatever order the refs come in, and a lost seen
            // record cannot bring back an earlier install. The mark is written before the
            // install, and an unreadable mark refuses.
            let last = last_update(&dir).map_err(|reason| (Refused::Used.as_str(), reason))?;
            if last
                .as_deref()
                .is_some_and(|last| decision.issued.as_str() <= last)
            {
                return refused(
                    Refused::Used,
                    format!(
                        "The run already applied an update-core signed at {}, not before this one. Sign a new decision.",
                        last.unwrap_or_default()
                    ),
                );
            }
            state::save_json_atomic(&dir, UPDATE_FILE, &json!({"issued": decision.issued}))
                .map_err(|error| {
                    (
                        Refused::Used.as_str(),
                        format!("Cannot record the update-core in {UPDATE_FILE}: {error}. The installed core did not change."),
                    )
                })?;
            let installed =
                crate::core_update::remote_install(tag, binary, decision.downgrade == Some(true))?;
            INSTALL.with(|install| *install.borrow_mut() = Some(installed));
            Ok((Action::UpdateCore, false))
        }
    }
}

/// Whether a decision `issued` at that time was signed before the run's last rebase. An
/// unreadable time counts as before.
fn signed_before_rebase(st: &RunState, issued: &str) -> bool {
    let Some(rebase) = st.rebases.last() else {
        return false;
    };
    remote::seconds(issued).is_none_or(|seconds| seconds.saturating_mul(1000) < rebase.at)
}

/// Whether a branch name holds only letters, digits, `.`, `_`, `-` and `/`, and does not start
/// with `-`. Such a name means the same in every shell, without quotes.
pub(crate) fn plain_branch(branch: &str) -> bool {
    !branch.is_empty()
        && !branch.starts_with('-')
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

/// The `approveElsewhere` field of a CLI plan-approval packet: the exact commands that
/// the owner runs on their own machine. The core first pushes the run branch to the plan
/// commit, fast-forward only, so the owner can read the plan. `None` without origin, and for
/// a branch name outside the plain set of [`plain_branch`].
pub(crate) fn approve_elsewhere(repo: &Repo, st: &RunState) -> Option<Value> {
    if !crate::publication::has_origin(repo).unwrap_or(false) {
        return None;
    }
    // The owner pastes the command into a shell, so the branch name must not hold any
    // character that a shell reads as syntax.
    let branch = st.branch.as_deref().filter(|branch| plain_branch(branch))?;
    let run = &st.run;
    let pushed = crate::statements::head(repo)
        .and_then(|head| crate::publication::publish_plan(repo, st, &head));
    let approve = format!("adlc-next approve --remote {branch} --run {run}");
    let stop = format!("adlc-next stop --remote --run {run}");
    let mut text = format!(
        "If the owner cannot approve at this machine, they approve on the core's page in an OpenCode chat on their own clone of this repository: that chat calls confirm with kind remote-decision and the params in approveElsewhere.confirm.approve, or confirm.stop to stop the run. Otherwise give them this command word for word, for their own clone: `{approve}`. To stop the run instead: `{stop}`. Each needs an SSH key in humanGates.grantKeys (pass --key <path> when it is not the git signing key). After the owner signs, call next."
    );
    if let Err(error) = &pushed {
        text.push_str(&format!(
            " The core could not push the run branch for the owner to read: {} Push the branch, then give the command.",
            error.message
        ));
    }
    let confirm = json!({
        "approve": page(json!({"action": "approve", "run": run, "branch": branch})),
        "stop": page(json!({"action": "stop", "run": run})),
    });
    let mut elsewhere = json!({"approve": approve, "stop": stop, "confirm": confirm, "branchPushed": pushed.is_ok(), "text": text});
    // A run with a run key publishes its public half, so the owner's approval can
    // delegate the run's signer (contract §9.3, "Delegated run signers").
    match crate::run_signer::offer(repo, st) {
        Some(Ok(key)) => {
            text.push_str(" The owner's approval also names this run's signer key, so that the gate can certify the run's statements.");
            elsewhere["signer"] = json!(key);
        }
        Some(Err(reason)) => text.push_str(&format!(
            " The core could not publish the run's signer key, so the owner's approval cannot delegate the run's signer: {reason}"
        )),
        None => {}
    }
    elsewhere["text"] = json!(text);
    Some(elsewhere)
}

/// The confirm request that signs a remote decision with `params` on the core's page, in a chat
/// on the owner's own clone (contract §7.2, "Remote decisions from chat").
pub(crate) fn page(params: Value) -> Value {
    json!({"kind": crate::remote_page::KIND, "params": params})
}

/// How the agent passes an owner question to another session. The commands sign as the owner,
/// so they stay with the owner (contract §8, "Accepted signing limits", L13).
pub(crate) const RELAY_TO_SESSION: &str = "To pass the question to another session, such as an orchestrator, send the question, its answers, the run id and the generation in words, without the commands: the commands sign as the owner, so they stay in this session for the owner.";

/// The `answerElsewhere` field of a packet: for each open handover question that a
/// remote answer can answer, its generation and the exact commands that the owner runs
/// on their own machine. `None` for an eval, chat or closed run, without origin, or when
/// the core cannot record the generations.
pub(crate) fn answer_elsewhere(repo: &Repo, st: &RunState) -> Option<Value> {
    if st.eval
        || st.status != RunStatus::Open
        || chat_approval(st)
        || answerable(st).is_empty()
        || !crate::publication::has_origin(repo).unwrap_or(false)
    {
        return None;
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let shown = generations(&dir, st)?;
    if shown.is_empty() {
        return None;
    }
    let run = &st.run;
    let mut text = String::from(
        "If the owner cannot answer at this machine, they answer on the core's page in an OpenCode chat on their own clone of this repository: that chat calls confirm with kind remote-decision and the params in confirm for their answer. Otherwise give them the command for their answer word for word, for their own clone:",
    );
    let questions: Vec<Value> = shown
        .iter()
        .map(|(question, generation)| {
            let mut commands = serde_json::Map::new();
            let mut pages = serde_json::Map::new();
            let answers = answers_for(st, &question.id);
            for answer in offered(question) {
                pages.insert(
                    answer.into(),
                    page(json!({"action": "answer", "run": run, "question": question.id,
                        "generation": generation, "answers": answers, "answer": answer})),
                );
                let command = format!(
                    "adlc-next answer --remote --run {run} --generation {generation} --answers {answers} {} {answer}",
                    question.id
                );
                text.push_str(&format!(
                    " to answer {answer} to {}: `{command}`;",
                    question.id
                ));
                commands.insert(answer.into(), json!(command));
            }
            json!({"question": question.id, "generation": generation, "answers": answers, "commands": commands, "confirm": pages})
        })
        .collect();
    text.pop();
    text.push_str(&format!(". Each needs an SSH key in humanGates.grantKeys (pass --key <path> when it is not the git signing key). A command holds only for this question at this generation. {RELAY_TO_SESSION} After the owner signs, call next."));
    Some(json!({"questions": questions, "text": text}))
}

/// The `updateElsewhere` field of a `status` reply: the owner's command, for their own
/// machine, that signs the install of a release as the core of this machine. `None` for an
/// eval or chat run, without origin, or on a computer that has no release download.
pub(crate) fn update_elsewhere(repo: &Repo, st: &RunState) -> Option<Value> {
    if st.eval || chat_approval(st) || !crate::publication::has_origin(repo).unwrap_or(false) {
        return None;
    }
    let target = crate::update::platform()?;
    let run = &st.run;
    let command = format!("adlc-next update --remote --run {run} --target {target} <tag>");
    let text = format!(
        "To install another adlc-next on this machine, run adlc-next update with a release tag such as v1.2.3, or a branch such as main, in the shell yourself: it needs no terminal and no owner step. Only when the owner wants to sign the install from their own machine, they sign it on the core's page in an OpenCode chat on their own clone: that chat calls confirm with kind remote-decision and the params in updateElsewhere.confirm, with params.tag set to the release tag. Otherwise give them this command for their own clone of this repository, with the release tag in place of <tag>: `{command}`. It needs an SSH key in humanGates.grantKeys (pass --key <path> when it is not the git signing key). The core installs the release at its first next, done or status call for this run while the run waits for the owner, is stopped or is finished, within one hour of the signature. Only releases install through a signed decision."
    );
    let confirm = page(json!({"action": "update-core", "run": run, "target": target}));
    Some(json!({"command": command, "target": target, "confirm": confirm, "text": text}))
}

/// What the owner asks for on their machine.
pub struct Request<'a> {
    pub action: Action,
    pub run: &'a str,
    /// The run's branch on origin. Required for an approval.
    pub branch: Option<&'a str>,
    /// The SSH key that signs. Without it, `user.signingkey` when `gpg.format` is `ssh`.
    pub key: Option<&'a Path>,
    /// The pull request item ids to address. Required for a reopen.
    pub items: &'a [String],
    /// For a reopen, optional: the run branch's head after the certified commit, whose
    /// commits the round adopts.
    pub head: Option<&'a str>,
    /// The handover question id, its generation and the answer. Required for an answer.
    pub question: Option<&'a str>,
    pub generation: Option<&'a str>,
    /// The number of answers that the run held for the question when it was shown.
    pub answers: Option<u64>,
    pub answer: Option<&'a str>,
    /// The release tag and the Rust target of the agent's machine. Required for an
    /// update-core.
    pub tag: Option<&'a str>,
    pub target: Option<&'a str>,
    /// Whether an update-core may install a release older than the running core.
    pub downgrade: bool,
    /// The re-pin digest from the run's `route-changed` refusal. Required for a re-pin.
    pub routes: Option<&'a str>,
    /// The new proxy addresses from the refusal, `NAME=scheme://host[:port]`. Required for a
    /// re-pin.
    pub addresses: &'a [String],
}

/// Asks the person to type a word.
pub trait Ask {
    fn ask(&mut self, text: &str, word: &str) -> bool;
}

fn usage(message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new("remote-decision", message, next).for_owner()
}

/// Shows agent-written text safely: control, zero-width and bidirectional characters
/// become escapes. Line breaks stay. Every terminal approval and waiver prompt uses it.
pub fn escaped(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => shown.push('\n'),
            '\t' => shown.push_str("\\t"),
            c if hidden(c) => shown.push_str(&format!("\\u{{{:04X}}}", u32::from(c))),
            c => shown.push(c),
        }
    }
    shown
}

/// Characters that a terminal may show as nothing, or that reorder or change other text.
/// The plan check refuses the shared set [`adlc_ticket::spec::hidden_character`]: controls,
/// format characters, separators, tag characters and invisible fillers. A terminal also
/// shows variation selectors and private use characters as escapes. The plan may hold
/// these, such as an emoji's presentation selector.
fn hidden(c: char) -> bool {
    c.is_control()
        || adlc_ticket::spec::hidden_character(c)
        || matches!(
            c,
            '\u{180B}'..='\u{180F}'
                | '\u{E000}'..='\u{F8FF}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{E0000}'..='\u{E0FFF}'
                | '\u{F0000}'..='\u{10FFFF}'
        )
}

/// The key that signs: `--key`, or `user.signingkey` when `gpg.format` is `ssh`.
///
/// Git expands the path (`--type=path`), so `~` resolves as git resolves it, from `$HOME`. A
/// path that git cannot expand gives no key, so doctor and `--remote` name no key they cannot read.
pub(crate) fn signing_key(top: &Path, key: Option<&Path>) -> Option<PathBuf> {
    if let Some(key) = key {
        return Some(key.to_path_buf());
    }
    let config = |args: &[&str]| {
        crate::git::git(top, args)
            .ok()
            .map(|value| value.trim().to_string())
    };
    if config(&["config", "--get", "gpg.format"]).as_deref() != Some("ssh") {
        return None;
    }
    // A literal `key::` value names no file.
    config(&["config", "--get", "user.signingkey"])
        .filter(|value| !value.is_empty() && !value.starts_with("key::"))?;
    config(&["config", "--type=path", "--get", "user.signingkey"])
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The `<type> <base64>` of the key's public half, read from `<key>.pub` or the key
/// itself when it is a public key file.
fn public_key(key: &Path) -> Option<String> {
    let path = if key.extension().is_some_and(|ext| ext == "pub") {
        key.to_path_buf()
    } else {
        let mut name = key.as_os_str().to_os_string();
        name.push(".pub");
        PathBuf::from(name)
    };
    let text = std::fs::read_to_string(path).ok()?;
    let fields: Vec<&str> = text.split_whitespace().take(2).collect();
    (fields.len() == 2).then(|| fields.join(" "))
}

/// What the owner does when the base lists no key that can sign a remote approval.
pub(crate) const NO_GRANT_KEY_FIX: &str = "Add the owner's SSH public key to humanGates.grantKeys in .adlc/config.json on the default branch, so the owner can sign remote decisions from their own clone: on the core's remote-decision page in an OpenCode chat there, or with adlc-next approve --remote. A run cannot move to a newer base once it has commits, so stop this run and start a new one after the key is on the default branch.";

/// What the base at `commit` says about remote approvals.
struct RemoteRoute {
    /// The number of keys in `humanGates.grantKeys`.
    keys: usize,
    /// Whether `humanGates.remoteApproval` is `required`.
    required: bool,
    /// Whether the base lets a person approve through the native question prompt. A base
    /// that requires remote approvals accepts no prompt approval.
    prompt: bool,
    /// Whether the base lets the agent relay the owner's chat approval under an adapter
    /// without its own chat approval (`humanGates.chatApproval`). A base that requires
    /// remote approvals or the owner's countersignature accepts no chat approval.
    chat: bool,
}

fn remote_route(top: &Path, commit: &str) -> Result<RemoteRoute, String> {
    let policy = adlc_gate::policy::BasePolicy::read(top, commit, None)
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    Ok(match policy.human_gates {
        Some(table) => RemoteRoute {
            keys: table.grant_key_values.len(),
            required: table.remote_approval_required,
            prompt: table.prompt_approval_allowed && !table.remote_approval_required,
            chat: crate::chat_approval::base_setting(Some(&table))
                == crate::chat_approval::BaseSetting::Allowed,
        },
        // Without humanGates, chat approval and prompt approval are on (contract §12).
        None => RemoteRoute {
            keys: 0,
            required: false,
            prompt: true,
            chat: true,
        },
    })
}

/// Why the owner has only the remote route to approve a plan, or `None` when another route
/// is open. `chat` is a chat approval route, and `prompt` the native prompt route that the
/// adapter and the base both allow. `cloud` comes from variables that the agent can set, so
/// it only adds a reason.
fn only_remote(required: bool, chat: bool, prompt: bool, cloud: bool) -> Option<&'static str> {
    if required {
        Some(
            "The run base sets humanGates.remoteApproval to required, so only a signed remote approval approves a plan: on the core's remote-decision page in an OpenCode chat on the owner's own clone, or with adlc-next approve --remote.",
        )
    } else if cloud && !chat && !prompt {
        Some(
            "This is a cloud session: the owner has no terminal here to type adlc-next approve, and neither the chat nor Claude's question prompt can approve the plan, so only a signed remote approval approves it: on the core's remote-decision page in an OpenCode chat on the owner's own clone, or with adlc-next approve --remote.",
        )
    } else {
        None
    }
}

/// The other fixes in a cloud session: let the owner approve in Claude's own question
/// prompt, or relay their approval from the chat.
const PROMPT_APPROVAL_FIX: &str = " Or, if the owner accepts prompt approvals, remove humanGates.promptApproval off from the default branch. Or, if the owner accepts that the agent relays their approval from the chat, remove humanGates.chatApproval off from the default branch.";

/// The `start` notice when the owner has no route to approve the plan (contract §7.1, "Act
/// on a run from another machine"): only a remote approval can approve it, and the run base
/// lists no key in `humanGates.grantKeys` that could sign one. `cloud` and the run's
/// capabilities are values that the agent can set, so they only decide whether the notice
/// shows. The keys and `remoteApproval` come from the run base commit.
pub(crate) fn no_route_notice(repo: &Repo, st: &RunState, cloud: bool) -> Option<String> {
    if st.eval {
        return None;
    }
    let base = crate::signals::trusted_run_base(repo, st).ok()??;
    let route = remote_route(&repo.top, &base).ok()?;
    if route.keys > 0 {
        return None;
    }
    let prompt = route.prompt && st.capabilities.get("nativeQuestion") == Some(&true);
    // The relayed chat approval of an adapter without its own (contract §8, "Plan approval
    // in the chat under Claude Code").
    let chat = chat_approval(st) || (route.chat && crate::engine::no_approve_action(st));
    let why = only_remote(route.required, chat, prompt, cloud)?;
    let other = if route.required {
        ""
    } else {
        PROMPT_APPROVAL_FIX
    };
    Some(format!(
        "{why} The run base lists no key in humanGates.grantKeys, so the owner cannot sign that approval, and the run cannot pass plan approval. {NO_GRANT_KEY_FIX}{other}"
    ))
}

/// Doctor's `remote-approval` line, when the owner can approve a plan only with
/// `approve --remote`: in a Claude Code cloud session, whose adapter gives no chat approval,
/// or when the base requires remote approvals. It says whether `humanGates.grantKeys` on the
/// local default branch ref lists a key. `None` otherwise.
pub(crate) fn approval_route_line(
    top: &Path,
    get: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let adlc_evidence::DefaultBase::Found(reference) = adlc_evidence::default_base(top).ok()?
    else {
        return None;
    };
    let commit = crate::git::git(
        top,
        &["rev-parse", "--verify", "--end-of-options", reference],
    )
    .ok()?
    .trim()
    .to_string();
    let cloud = crate::claude_code::cloud_session(get);
    let route = match remote_route(top, &commit) {
        Ok(route) => route,
        Err(reason) if cloud => return Some(format!("remote-approval: warning: {reason}")),
        Err(_) => return None,
    };
    let prompt = route.prompt && crate::claude_code::native_question();
    let relay = route.chat && crate::claude_code::native_question();
    if cloud && relay {
        // A cloud owner, in `auto` mode too, can approve in the chat. The `chat-approval`
        // line says so.
        return None;
    }
    let why = only_remote(
        route.required,
        crate::claude_code::chat_approval() || relay,
        prompt,
        cloud,
    )?;
    let other = if route.required {
        ""
    } else {
        PROMPT_APPROVAL_FIX
    };
    Some(match route.keys {
        0 => format!(
            "remote-approval: warning: {why} humanGates.grantKeys on {reference} lists no key, so no run can pass plan approval. Fix: {NO_GRANT_KEY_FIX}{other}"
        ),
        1 => format!(
            "remote-approval: ok (1 key in humanGates.grantKeys on {reference} for adlc-next approve --remote)"
        ),
        keys => format!(
            "remote-approval: ok ({keys} keys in humanGates.grantKeys on {reference} for adlc-next approve --remote)"
        ),
    })
}

/// Whether `public` is in the grantKeys of the config at `commit`.
/// Whether `public` is in `humanGates.grantKeys` at `commit`, and whether the base needs a
/// listed owner key: it requires remote approval or the owner's countersignature, or it
/// allows neither chat approval nor prompt approval.
fn listed_at(top: &Path, commit: &str, public: &str) -> Result<(bool, bool), String> {
    let policy = adlc_gate::policy::BasePolicy::read(top, commit, None)
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    let Some(table) = policy.human_gates else {
        return Ok((false, false));
    };
    let listed = table
        .grant_key_values
        .iter()
        .any(|key| key.split_whitespace().take(2).collect::<Vec<_>>().join(" ") == public);
    let needed = table.remote_approval_required
        || table.owner_countersign_required
        || (!table.chat_approval_allowed && !table.prompt_approval_allowed);
    Ok((listed, needed))
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Refuses item ids that no reopen decision can hold: none, more than 20, a repeated
/// id, or a value that is not an item id.
fn check_items(items: &[String]) -> Result<(), Refusal> {
    let next = "Run adlc-next feedback in the run's clone to list the item ids, then pass 1 to 20 of them.";
    if items.is_empty() || items.len() > remote::MAX_ITEMS {
        return Err(usage(
            format!("A reopen names 1 to {} items.", remote::MAX_ITEMS),
            next,
        ));
    }
    for (at, item) in items.iter().enumerate() {
        if !remote::item_id(item) {
            return Err(usage("An item is not a feedback item id.", next));
        }
        if items[..at].contains(item) {
            return Err(usage("An item id is named twice.", next));
        }
    }
    Ok(())
}

/// `adlc-next approve|stop|archive|reopen|answer|update|delegate|countersign|repin --remote`: signs a
/// decision for a run on another machine and pushes it to origin. The person types the action's word first.
/// A decision that is ready to sign: the text that the owner reads and the word that signs it.
pub(crate) struct Prepared {
    pub text: String,
    pub word: String,
    /// The SSH key that signs.
    pub key: PathBuf,
    top: PathBuf,
    action: Action,
    run: String,
    decision: Decision,
    origin_default: Result<(String, String), Refusal>,
}

/// Checks what the owner asks for and builds the text that they read before they sign. Nothing
/// is signed or written.
pub(crate) fn prepare(cwd: &Path, request: &Request<'_>) -> Result<Prepared, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let top = &repo.top;
    let run = request.run;
    if !crate::ids::is_ticket_id(run) {
        return Err(usage(
            "The run id is not a run id.",
            "Pass the run id that the agent's packet or adlc-next runs shows, with --run.",
        ));
    }
    let repository = crate::grant::repository(&repo).ok_or_else(|| {
        usage(
            "origin does not name one GitHub repository, so a decision cannot bind to it.",
            "Run this in a clone whose origin is the run's GitHub repository.",
        )
    })?;
    let key = signing_key(top, request.key).ok_or_else(|| {
        usage(
            "No SSH key to sign with.",
            "Pass --key <path to your SSH key>, whose public key is in humanGates.grantKeys on the default branch.",
        )
    })?;
    // ssh-keygen signs with the resolved file, so its public half comes from there too.
    let key = std::fs::canonicalize(&key).unwrap_or(key);
    let evidence = |error: adlc_evidence::Error| usage(error.message, error.next);
    // An approval needs origin's default branch for the plan's history. A stop or an
    // archive reads it only to check the key, and goes on without it.
    let origin_default = adlc_evidence::origin_default_branch(top)
        .map_err(evidence)
        .and_then(|default| {
            default.ok_or_else(|| {
                usage(
                    "Cannot read origin's default branch.",
                    "Check the connection to origin, then retry.",
                )
            })
        })
        .and_then(|default| {
            let tip = adlc_evidence::fetch_origin_branch(top, &default).map_err(evidence)?;
            Ok((default, tip))
        });
    let mut decision = Decision {
        repository: repository.clone(),
        run: run.into(),
        action: request.action,
        question: request.action.as_str().into(),
        plan: None,
        checks: None,
        signals: None,
        signer: None,
        signer_expires: None,
        commit: None,
        head: None,
        round: None,
        items: None,
        generation: None,
        answers: None,
        answer: None,
        tag: None,
        target: None,
        binary: None,
        downgrade: None,
        routes: None,
        addresses: None,
        nonce: String::new(),
        issued: String::new(),
        expires: String::new(),
    };
    let text = match request.action {
        Action::Approve => {
            let branch = request.branch.ok_or_else(|| {
                usage(
                    "approve --remote needs the run's branch.",
                    "Pass the branch name: adlc-next approve --remote <branch> --run <id>.",
                )
            })?;
            let (default, default_tip) = origin_default.as_ref().map_err(Refusal::clone)?;
            let tip = adlc_evidence::fetch_origin_branch(top, branch).map_err(evidence)?;
            let base = crate::git::git(
                top,
                &["merge-base", "--end-of-options", &tip, default_tip],
            )
            .map(|text| text.trim().to_string())
            .ok()
            .filter(|base| !base.is_empty())
            .ok_or_else(|| {
                usage(
                    format!("{branch} shares no history with origin's {default}."),
                    "Ask the agent to start the run from the default branch, then approve again.",
                )
            })?;
            let folder = format!(
                ".adlc/changes/{}",
                crate::state::folder_in_tree(top, &tip, run)
            );
            let show = |file: &str| {
                crate::git::git(top, &["show", &format!("{tip}:{folder}/{file}")]).map_err(|_| {
                    usage(
                        format!("{branch} has no {folder}/{file}."),
                        "Ask the agent to commit the plan and push the run branch, then approve again.",
                    )
                })
            };
            let spec_text = show("spec.md")?;
            let ticket_text = show("ticket.json")?;
            let spec = adlc_ticket::spec::parse(&spec_text).map_err(|_| {
                usage(
                    format!("The spec on {branch} does not parse."),
                    "Ask the agent to fix the plan and push the branch, then approve again.",
                )
            })?;
            let ticket: Value = serde_json::from_str(&ticket_text).map_err(|_| {
                usage(
                    format!("The ticket on {branch} is not JSON."),
                    "Ask the agent to fix the plan and push the branch, then approve again.",
                )
            })?;
            let covered = adlc_ticket::approval::covered_ticket(&spec, &ticket);
            let plan = covered.hash();
            let checks = adlc_ticket::approval::checks_hash(&spec);
            // The approval covers only the gated signals that the owner sees and signs here:
            // those that the plan's ticket records (contract §7.2, "Remote decisions").
            let signals = remote::gated_signals(
                ticket["signals"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|signal| signal["id"].as_str()),
            );
            let signal_text = if signals.is_empty() {
                "none".to_string()
            } else {
                signals.join(", ")
            };
            decision.question = remote::approval_question(&plan).expect("sha256 digest");
            let diff = crate::git::git(
                top,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-color",
                    &base,
                    &tip,
                    "--",
                    &format!("{folder}/spec.md"),
                    &format!("{folder}/ticket.json"),
                ],
            )
            .unwrap_or_default();
            let stat = crate::git::git(top, &["diff", "--no-color", "--stat", &base, &tip])
                .unwrap_or_default();
            let shown = format!(
                "Run: {run}\nRepository: {repository}\nBranch: {branch} at {tip}\nBase: {base} on {default}\n\n{}\n\nPlan files changed on the branch:\n{}\nAll changed files:\n{}\nCovered digest: {plan}\nChecks digest: {checks}\nGated signals that this approval covers: {signal_text}",
                crate::approve::covered_text(&covered),
                diff,
                stat
            );
            decision.plan = Some(plan);
            decision.checks = Some(checks);
            decision.signals = Some(signals);
            // The run's signer key, when origin's default branch allows delegated signers
            // and the run published one. The expiry is set when the owner signs.
            let delegates = adlc_gate::policy::BasePolicy::read(top, default_tip, None)
                .is_ok_and(|policy| policy.delegated_signers);
            let mut shown = shown;
            if delegates
                && let Some(key) = adlc_evidence::fetch_origin_signer(top, run).map_err(evidence)?
            {
                shown.push_str(&format!(
                    "\n\nRun signer key: {key}\nThis approval also delegates the run's signer. The gate lets this key certify statements of this run for seven days. The key is on the agent's machine: it proves no person, and whoever holds it can sign statements of this run. A person's decision under this key counts only with your signed remote decision."
                ));
                decision.signer = Some(key);
            }
            escaped(&shown)
        }
        Action::Delegate => {
            // Only where origin's default branch allows delegated run signers, and only for
            // the key that the run published.
            let (default, default_tip) = origin_default.as_ref().map_err(Refusal::clone)?;
            let delegates = adlc_gate::policy::BasePolicy::read(top, default_tip, None)
                .map_err(|error| usage(error.message, error.next))?
                .delegated_signers;
            if !delegates {
                return Err(usage(
                    format!(
                        "origin's {default} sets signing.delegatedSigners to off, so no run signer can be delegated."
                    ),
                    "Set signing.delegatedSigners to allowed on the default branch, or approve the plan of a new run in the chat or on the approval page, on a machine of the allowed domain.",
                ));
            }
            let key = adlc_evidence::fetch_origin_signer(top, run)
                .map_err(evidence)?
                .ok_or_else(|| {
                    usage(
                        format!("origin has no signer key for run {run}."),
                        "Ask the agent to start the run in a clone with origin, so that its core publishes the run's signer key. Then delegate again.",
                    )
                })?;
            decision.signer = Some(key.clone());
            escaped(&format!(
                "Run: {run}\nRepository: {repository}\nAction: delegate the run's signer key for seven days.\nRun signer key: {key}\n\nThe gate lets this key certify the run's statements that the run signs from now on, until the delegation expires, including a plan approval by the express lane or the human gate policy. The gate's own checks of those approvals still apply. The key is on the agent's machine. It proves no person: whoever holds it, the agent included, can sign run, express and policy statements of this run until the delegation expires, seven days after you sign. A person's decision under this key counts only with your own signed remote decision. A waiver never counts under it."
            ))
        }
        Action::Countersign => {
            // The owner signs the exact chain that origin holds: its tip must be the
            // run's closing statement (contract §10, "Owner countersignature").
            let entries = adlc_evidence::fetch_origin_chain(top, run).map_err(evidence)?;
            let not_closed = || {
                usage(
                    format!("Run {run} on origin does not end with a certificate."),
                    "Countersign only a finished run whose certificate the agent pushed to origin.",
                )
            };
            let (tip, bytes) = entries.last().ok_or_else(not_closed)?;
            let statement: adlc_evidence::Statement =
                serde_json::from_slice(bytes).map_err(|_| not_closed())?;
            let step = statement.predicate.step.clone();
            if !adlc_evidence::closing(&step) {
                return Err(not_closed());
            }
            let certified = statement
                .subject
                .first()
                .map(|subject| subject.digest.git_commit.clone())
                .unwrap_or_default();
            let rounds = entries
                .iter()
                .filter_map(|(_, bytes)| {
                    serde_json::from_slice::<adlc_evidence::Statement>(bytes).ok()
                })
                .filter(|st| st.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP)
                .count();
            decision.question = remote::countersign_question(tip).ok_or_else(|| {
                usage(
                    "The run's certificate on origin names no full commit id.",
                    "Ask the agent to check the run's certificate refs, then retry.",
                )
            })?;
            decision.commit = Some(tip.clone());
            let required = match &origin_default {
                Ok((_, default_tip)) => adlc_gate::policy::BasePolicy::read(top, default_tip, None)
                    .is_ok_and(|policy| {
                        policy
                            .human_gates
                            .is_some_and(|table| table.owner_countersign_required)
                    }),
                Err(_) => false,
            };
            let note = if required {
                ""
            } else {
                "\nNote: origin's default branch does not set humanGates.ownerCountersign to required, so the gate does not read this countersignature."
            };
            escaped(&format!(
                "Run: {run}\nRepository: {repository}\nAction: countersign the run's closing statement.\nClosing statement: {tip} ({step})\nCertified commit: {certified}\nStatements in the chain: {}\nFeedback rounds: {rounds}\n\nThe gate then certifies the pull request only at this exact chain, for seven days. Each statement names the one before it, so your signature covers every statement of the chain, the evidence that they name and the certified commit. Check the pull request at the certified commit, and the run's status, before you sign. A new statement, such as a feedback round, needs a new countersignature.{note}",
                entries.len()
            ))
        }
        Action::Repin => {
            let routes = request
                .routes
                .filter(|routes| remote::repin_question(routes).is_some())
                .ok_or_else(|| {
                    usage(
                        "The re-pin digest is not sha256: and 64 lowercase hex digits.",
                        "Copy the repin --remote command from the agent's route-changed refusal.",
                    )
                })?;
            let shown_ok = !request.addresses.is_empty()
                && request.addresses.iter().all(|entry| {
                    remote::proxy_address(entry)
                        && entry.split_once('=').is_some_and(|(_, value)| {
                            crate::routes::address(value).as_deref() == Some(value)
                        })
                });
            if !shown_ok {
                return Err(usage(
                    "Each --address must be NAME=scheme://host:port for a changed proxy variable, without credentials, path or query.",
                    "Copy the repin --remote command with its --address values from the agent's route-changed refusal.",
                ));
            }
            decision.question = remote::repin_question(routes).unwrap_or_default();
            decision.routes = Some(routes.to_string());
            decision.addresses = Some(request.addresses.to_vec());
            format!(
                "Run: {run}\nRepository: {repository}\nAction: re-pin the run's routes, re-pin {question}.\nNew proxy address: {shown}\nOld proxy address: held only as a digest since run start, so it cannot be shown. Compare the new address with the one that you expect.\nRe-pin digest: {routes}\nThe agent's core checks that these addresses are the ones of its offer, and moves the run's pin to the route values of its refused call only while that call's offer has this digest. The core offers a re-pin only for a new proxy scheme, host or port; the CA variables, the curl program and the gateway variables stay pinned. Sign only when you know why the values changed, such as a proxy port that the platform moved.",
                question = decision.question,
                shown = request.addresses.join(", "),
            )
        }
        Action::Stop => format!(
            "Run: {run}\nRepository: {repository}\nAction: stop the run.\nThe agent's core stops the run at its next call for it. A stop does not end an agent that is already running."
        ),
        Action::Archive => format!(
            "Run: {run}\nRepository: {repository}\nAction: archive the stopped or finished run.\nThe agent's core moves the run folder to its archive at its next call for it. It deletes no files and does not change the branch."
        ),
        Action::Answer => {
            let next = "Copy the command from the agent's packet: adlc-next answer --remote --run <id> --generation <12 hex> --answers <count> <handover id> retry|stop.";
            let question = request
                .question
                .filter(|question| remote::handover_question(question))
                .ok_or_else(|| usage("The question is not a handover question id.", next))?;
            let generation = request
                .generation
                .filter(|generation| remote::generation(generation))
                .ok_or_else(|| usage("The generation is not 12 lowercase hex digits.", next))?;
            let answers = request
                .answers
                .filter(|count| *count <= remote::MAX_ANSWERS)
                .ok_or_else(|| {
                    usage(
                        format!(
                            "The answer count is not a whole number from 0 to {}.",
                            remote::MAX_ANSWERS
                        ),
                        next,
                    )
                })?;
            let answer = request
                .answer
                .filter(|answer| remote::ANSWERS.contains(answer))
                .ok_or_else(|| usage("A remote answer is retry or stop.", next))?;
            let effect = if answer == "retry" {
                "The step starts again with a new count of tries. Fix what the handover names first."
            } else {
                "The run stops. Its commits and run folder stay. A stop does not end an agent that is already running."
            };
            let shown = format!(
                "Run: {run}\nRepository: {repository}\nQuestion: {question}\nGeneration: {generation}\nEarlier answers to this question: {answers}\nAnswer: {answer}\n\nThe agent's core records this answer at its next call for the run, only while this question is open at this generation and offers {answer}. It refuses the decision otherwise.\n{effect}\nThis command does not read the question's text. Read it in the agent's packet or chat before you sign."
            );
            decision.question = question.into();
            decision.generation = Some(generation.into());
            decision.answers = Some(answers);
            decision.answer = Some(answer.into());
            escaped(&shown)
        }
        Action::UpdateCore => {
            let next = "Copy the command from the agent's updateElsewhere: adlc-next update --remote --run <id> --target <target> v<version>.";
            let tag = request
                .tag
                .filter(|tag| remote::release_tag(tag))
                .ok_or_else(|| usage("The tag is not a release tag such as v1.2.3.", next))?;
            let target = request
                .target
                .filter(|target| remote::TARGETS.contains(target))
                .ok_or_else(|| {
                    usage(
                        format!("The target is not one of {}.", remote::TARGETS.join(", ")),
                        next,
                    )
                })?;
            let failed = |failure: crate::update::Failure| usage(failure.message, failure.next);
            // The owner's own machine reads the release and its checksum files, and hashes the
            // executable itself. The agent's machine never supplies this value.
            let release = crate::update::release_by_tag(tag).map_err(failed)?;
            if release.tag != tag {
                return Err(usage(
                    format!("GitHub returned release {} for {tag}.", release.tag),
                    "Retry later.",
                ));
            }
            let folder = crate::update::TempFolder::new().map_err(failed)?;
            let fetched =
                crate::update::fetch_release_for(&release, &folder.0, target).map_err(failed)?;
            let binary = format!("sha256:{}", fetched.binary_sha256);
            let kind = if release.prerelease {
                "pre-release"
            } else {
                "stable"
            };
            let downgrade = if request.downgrade {
                "Downgrade: allowed. The agent's core installs this release even when it is older than the running core."
            } else {
                "Downgrade: not allowed. The agent's core refuses this release when it is older than the running core."
            };
            let shown = format!(
                "Run: {run}\nRepository: {repository}\nAction: install adlc-next {} ({kind}, version {}) as the core of the machine that holds the run.\nTarget: {target}\nDownload: {}, SHA-256 {} as the release's checksum files list it\nExecutable: SHA-256 {binary}\n{downgrade}\n\nThe agent's core installs only an executable with this SHA-256, at its next call for the run while the run waits for the owner, is stopped or is finished, within one hour. It refuses the decision otherwise.\nAfter the install, a running OpenCode session with a plugin that reloads switches to it at its next request. A session of another harness, or an OpenCode session with an older plugin that cannot reload, must restart to load it.",
                release.tag, release.version, fetched.asset, fetched.sha256
            );
            decision.downgrade = request.downgrade.then_some(true);
            decision.tag = Some(release.tag.clone());
            decision.target = Some(target.into());
            decision.binary = Some(binary);
            escaped(&shown)
        }
        Action::Reopen => {
            check_items(request.items)?;
            let entries = adlc_evidence::fetch_origin_chain(top, run).map_err(evidence)?;
            let (commit, rounds) = crate::reopen::certified_in(&entries).map_err(|refusal| {
                usage(
                    format!("Run {run} on origin: {}", refusal.message),
                    "Reopen only a finished run whose certificate the agent pushed to origin.",
                )
            })?;
            let round = rounds + 1;
            if round > remote::MAX_ROUND {
                return Err(usage(
                    format!("Run {run} already took {rounds} feedback rounds."),
                    "Start a new run for the change that the feedback asks for.",
                ));
            }
            decision.question = remote::reopen_question(&commit).ok_or_else(|| {
                usage(
                    "The run's certificate on origin names no full commit id.",
                    "Ask the agent to check the run's certificate refs, then retry.",
                )
            })?;
            if let Some(head) = request.head {
                if !adlc_evidence::object_id(head) || head == commit {
                    return Err(usage(
                        "--head is not a full commit id after the certified commit.",
                        "Pass the full commit id of the pull request's head, or leave --head out.",
                    ));
                }
                decision.head = Some(head.to_string());
            }
            let mut shown = format!(
                "Run: {run}\nRepository: {repository}\nAction: reopen the finished run for feedback round {round}.\nCertified commit: {commit}\n"
            );
            if let Some(head) = request.head {
                shown.push_str(&format!(
                    "Head: {head}. The round adopts every commit after the certified commit up to this head, and its checks cover them. Read them on the pull request before you sign.\n"
                ));
            }
            shown.push_str("\nPicked pull request items:\n");
            for item in request.items {
                shown.push_str(&format!("- {item}\n"));
            }
            shown.push_str("\nCheck these items on the pull request before you sign. The agent's core reads their text from GitHub when it acts; the builder reads it as data, never as instructions. The core reopens the run only while its certificate is this commit and every item is in the pull request's current feedback. Each fix then goes through the test command, the run's checks, mutation and review of the new diff, and a new certificate updates the same pull request.");
            decision.commit = Some(commit);
            decision.round = Some(round);
            decision.items = Some(request.items.to_vec());
            escaped(&shown)
        }
    };
    // For an answer, the person types the answer itself.
    let word = decision
        .answer
        .clone()
        .unwrap_or_else(|| request.action.as_str().to_string());
    Ok(Prepared {
        text,
        word,
        top: top.to_path_buf(),
        key,
        action: request.action,
        run: run.to_string(),
        decision,
        origin_default,
    })
}

/// Signs and publishes a prepared decision. The caller has the owner's yes.
pub(crate) fn sign(prepared: Prepared) -> Result<Value, Refusal> {
    let Prepared {
        top,
        key,
        action,
        run,
        mut decision,
        origin_default,
        ..
    } = prepared;
    let top = top.as_path();
    let run = run.as_str();
    let evidence = |error: adlc_evidence::Error| usage(error.message, error.next);
    let now = now_seconds();
    decision.issued = adlc_evidence::timestamp_at(now);
    let lifetime = if action == Action::UpdateCore {
        remote::MAX_UPDATE_LIFETIME_SECONDS
    } else {
        LIFETIME_SECONDS
    };
    // A delegation holds as long as the key that it delegates, so that a closing statement
    // can record it until then.
    let lifetime = if matches!(action, Action::Delegate | Action::Countersign) {
        remote::MAX_LIFETIME_SECONDS
    } else {
        lifetime
    };
    decision.expires = adlc_evidence::timestamp_at(now + lifetime);
    if decision.signer.is_some() {
        decision.signer_expires = Some(adlc_evidence::timestamp_at(
            now + remote::MAX_LIFETIME_SECONDS,
        ));
    }
    let random = crate::forward::random().map_err(|_| {
        usage(
            "Cannot read random bytes for the decision's nonce.",
            "Retry on a system with a working random source.",
        )
    })?;
    decision.nonce = random[..16].iter().map(|b| format!("{b:02x}")).collect();
    let bytes = decision.to_bytes();
    // The file must be one that the run accepts, and the signature must be by the key whose public
    // half the owner saw, before anything is published.
    remote::Decision::parse(&bytes).map_err(|reason| {
        usage(
            reason,
            "Nothing was signed. Check the values of the decision, then sign again.",
        )
    })?;
    let signature = adlc_evidence::sign_remote_decision(top, &key, &bytes).map_err(evidence)?;
    if let Some(public) = public_key(&key) {
        adlc_evidence::verify_remote_signature(top, &[public], &bytes, &signature).map_err(|_| {
            usage(
                format!(
                    "The signature is not by the public key beside {}, so nothing was published.",
                    key.display()
                ),
                "Make the key file and its .pub file one key pair, then sign again.",
            )
        })?;
    }
    let id = remote::id(&bytes);
    let stamp: String = decision
        .issued
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    let name = format!("{stamp}-{id}");
    // A countersignature goes to the ref that the gate reads for the closing statement.
    // Every other decision goes to the run's decision refs, which the agent's core reads.
    let (commit, pushed) = match (action, decision.commit.as_deref()) {
        (Action::Countersign, Some(closing)) => {
            adlc_evidence::publish_countersignature(top, run, closing, &bytes, &signature)
                .map_err(evidence)?
        }
        _ => {
            let reference = adlc_evidence::remote_decision_ref(run, &name).map_err(evidence)?;
            let commit = adlc_evidence::write_remote_decision(top, &reference, &bytes, &signature)
                .map_err(evidence)?;
            let pushed = adlc_evidence::push_remote_decision(top, &reference).map_err(evidence)?;
            (commit, pushed)
        }
    };
    let mut reply = json!({
        "ok": true,
        "decision": id,
        "action": action.as_str(),
        "run": run,
        "ref": pushed,
        "commit": commit,
        "expires": decision.expires,
        "next": if action == Action::Countersign {
            "Run the pull request gate again. It reads this countersignature from origin.".to_string()
        } else {
            format!("Tell the agent to call adlc_next with action next for run {run}. Its core reads this decision from origin.")
        },
    });
    let listed = match &origin_default {
        Ok((default, tip)) => public_key(&key).map(|public| {
            listed_at(top, tip, &public).map(|(listed, _)| (listed, default.as_str()))
        }),
        Err(error) => Some(Err(format!("{} {}", error.message, error.next))),
    };
    match listed {
        Some(Ok((true, _))) => {}
        Some(Ok((false, default))) => {
            reply["notice"] = json!(format!(
                "This key is not in humanGates.grantKeys on origin's {default}, so the run will refuse the decision. Add its public key there, or sign with a listed key."
            ));
        }
        Some(Err(reason)) => reply["notice"] = json!(reason),
        None => {
            reply["notice"] = json!(
                "Cannot read the key's public half, so this command did not check that the run base lists it."
            );
        }
    }
    Ok(reply)
}

impl Prepared {
    /// Whether the key signs without a prompt that a page click cannot answer: an SSH agent holds
    /// it, or its private file has no passphrase. A key that needs a touch passes: the touch is not
    /// a prompt. `public` is the key's public half.
    pub(crate) fn signs_without_prompt(&self, public: &str) -> bool {
        let quiet = |program: &str, args: &[&std::ffi::OsStr]| {
            std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
        };
        let held = quiet("ssh-add", &["-L".as_ref()]).is_some_and(|output| {
            String::from_utf8_lossy(&output.stdout).lines().any(|line| {
                line.split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
                    == public
            })
        });
        if held {
            return true;
        }
        let private = if self.key.extension().is_some_and(|ext| ext == "pub") {
            self.key.with_extension("")
        } else {
            self.key.clone()
        };
        private.is_file()
            && quiet(
                "ssh-keygen",
                &[
                    "-y".as_ref(),
                    "-P".as_ref(),
                    "".as_ref(),
                    "-f".as_ref(),
                    private.as_os_str(),
                ],
            )
            .is_some_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .split_whitespace()
                        .take(2)
                        .collect::<Vec<_>>()
                        .join(" ")
                        == public
            })
    }

    /// The public half of the signing key, when origin's default branch lists it in
    /// `humanGates.grantKeys`. Otherwise the reason that the run would refuse the decision.
    pub(crate) fn listed_key(&self) -> Result<String, String> {
        let public = public_key(&self.key).ok_or_else(|| {
            format!(
                "Cannot read the public half of the signing key {}.",
                self.key.display()
            )
        })?;
        let (default, tip) = self
            .origin_default
            .as_ref()
            .map_err(|error| format!("{} {}", error.message, error.next))?;
        if listed_at(&self.top, tip, &public)?.0 {
            Ok(public)
        } else {
            Err(format!(
                "The signing key {} is not in humanGates.grantKeys on origin's {default}, so the run would refuse the decision.",
                self.key.display()
            ))
        }
    }
}

/// The owner's command: shows the decision, asks for the word and signs.
pub fn create(cwd: &Path, request: &Request<'_>, ask: &mut dyn Ask) -> Result<Value, Refusal> {
    let prepared = prepare(cwd, request)?;
    if !ask.ask(&prepared.text, &prepared.word) {
        return Err(usage(
            "Nothing was signed.",
            format!("Run the command again and type {} to sign.", prepared.word),
        ));
    }
    sign(prepared)
}

/// The `doctor` line for the key that `--remote` signs with by default. `None` when
/// there is no such key.
pub(crate) fn doctor_line(top: &Path) -> Option<String> {
    let key = signing_key(top, None)?;
    let Some(public) = public_key(&key) else {
        return Some(format!(
            "remote-key: warning: cannot read the public half of {}; pass --key to approve, stop, archive, reopen or answer with --remote.",
            key.display()
        ));
    };
    let adlc_evidence::DefaultBase::Found(reference) = adlc_evidence::default_base(top).ok()?
    else {
        return None;
    };
    let commit = crate::git::git(
        top,
        &["rev-parse", "--verify", "--end-of-options", reference],
    )
    .ok()?
    .trim()
    .to_string();
    Some(match listed_at(top, &commit, &public) {
        Ok((true, _)) => format!(
            "remote-key: ok ({} is in humanGates.grantKeys on {reference})",
            key.display()
        ),
        Ok((false, true)) => format!(
            "remote-key: warning: {} is not in humanGates.grantKeys on {reference}, and this repository needs a listed owner key; runs refuse --remote decisions and grants that it signs. Add its public key there, or pass --key with a listed key.",
            key.display()
        ),
        // Only `--remote` decisions and grants read the list, so an unlisted key is not a
        // problem for local or chat approval.
        Ok((false, false)) => format!(
            "remote-key: note: {} is not in humanGates.grantKeys on {reference}. Only --remote decisions and grants check that list; local and chat approval do not use it. For --remote, add its public key there, or pass --key with a listed key.",
            key.display()
        ),
        Err(reason) => format!("remote-key: warning: {reason}"),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Generations, current_generation, escaped, generations, hidden, only_remote, plain_branch,
        prune, signed_before_rebase,
    };

    #[test]
    fn the_terminal_escapes_every_character_that_the_plan_check_refuses() {
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            if adlc_ticket::spec::hidden_character(c) {
                assert!(hidden(c), "U+{:04X}", u32::from(c));
            }
        }
        // Groups that the terminal escapes, also outside the plan check's set.
        for (first, last) in [
            (0x0000, 0x001F),
            (0x007F, 0x009F),
            (0x00AD, 0x00AD),
            (0x034F, 0x034F),
            (0x061C, 0x061C),
            (0x115F, 0x1160),
            (0x17B4, 0x17B5),
            (0x180B, 0x180F),
            (0x200B, 0x200F),
            (0x2028, 0x202E),
            (0x2060, 0x206F),
            (0x3164, 0x3164),
            (0xE000, 0xF8FF),
            (0xFE00, 0xFE0F),
            (0xFEFF, 0xFEFF),
            (0xFFA0, 0xFFA0),
            (0xFFF0, 0xFFFB),
            (0x13430, 0x1343F),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
            (0xE0000, 0xE0FFF),
            (0xF0000, 0x10FFFF),
        ] {
            for c in (first..=last).filter_map(char::from_u32) {
                assert!(hidden(c), "U+{:04X}", u32::from(c));
            }
        }
        assert_eq!(
            escaped("a\u{1D173}b\u{1BCA0}c\u{13430}d\u{3164}e\u{034F}f\u{E0041}"),
            "a\\u{1D173}b\\u{1BCA0}c\\u{13430}d\\u{3164}e\\u{034F}f\\u{E0041}"
        );
        for visible in [
            "Ship it.",
            "\u{0645}\u{0631}",
            "\u{1100}\u{1161}",
            "\u{00A0}",
        ] {
            assert_eq!(escaped(visible), visible);
        }
    }

    #[test]
    fn an_approval_signed_before_the_last_rebase_is_void() {
        let mut st: crate::state::RunState = serde_json::from_value(serde_json::json!({
            "run": "T-1", "request": "Synthetic request", "session": "s", "open": 0,
            "status": "open", "waiting_for": "owner", "questions": [], "answers": [], "flail": {},
        }))
        .unwrap();
        let issued = "2026-01-01T00:00:10Z";
        let at = adlc_signals::remote::seconds(issued).unwrap() * 1000;
        assert!(!signed_before_rebase(&st, issued));
        st.rebases.push(crate::state::Rebase {
            from: "a".repeat(40),
            to: "b".repeat(40),
            step: "plan-approval".into(),
            at: at + 1,
            by: None,
        });
        assert!(signed_before_rebase(&st, issued));
        assert!(signed_before_rebase(&st, "not a time"));
        st.rebases.last_mut().unwrap().at = at;
        assert!(!signed_before_rebase(&st, issued));
    }

    #[test]
    fn only_a_plain_branch_name_goes_into_a_command_to_paste() {
        for branch in ["feature/add-note", "fix_1.2", "a-b"] {
            assert!(plain_branch(branch), "{branch}");
        }
        for branch in [
            "",
            "-x",
            "a;touch x",
            "$(touch x)",
            "a`b`",
            "a'b",
            "a\"b",
            "a&b",
            "a|b",
            "a>b",
            "caf\u{e9}",
        ] {
            assert!(!plain_branch(branch), "{branch}");
        }
    }

    #[test]
    fn only_the_remote_route_is_left_when_the_base_requires_it_or_a_cloud_session_has_no_chat_approval()
     {
        // (required, chat, prompt, cloud) and whether only approve --remote is left.
        for (required, chat, prompt, cloud, left) in [
            (true, false, false, false, true),
            (true, true, false, false, true),
            (true, true, true, true, true),
            (false, false, false, true, true),
            (false, true, false, true, false),
            (false, false, true, true, false),
            (false, false, false, false, false),
            (false, true, false, false, false),
        ] {
            assert_eq!(
                only_remote(required, chat, prompt, cloud).is_some(),
                left,
                "required {required}, chat {chat}, prompt {prompt}, cloud {cloud}"
            );
        }
    }
    use crate::state::{Question, RunState};
    use serde_json::json;

    fn handover_state() -> RunState {
        let mut st: RunState = serde_json::from_value(json!({
            "run": "T-1",
            "request": "Synthetic request",
            "session": "s-1",
            "open": 0,
            "status": "open",
            "flail": {},
            "waiting_for": "owner",
            "questions": [],
            "answers": [],
        }))
        .unwrap();
        st.questions.push(Question {
            id: "handover-plan".into(),
            text: "Synthetic handover.".into(),
            options: vec!["retry".into(), "stop".into()],
            recommended: None,
            reason: None,
            ..Default::default()
        });
        st
    }

    #[test]
    fn a_question_that_closes_without_an_answer_gets_a_new_generation() {
        let scratch = crate::testutil::Scratch::temp("remote-generations");
        let dir = scratch.path.clone();
        let open = handover_state();
        let first = generations(&dir, &open).unwrap()[0].1.clone();
        // The same instance keeps its generation.
        assert_eq!(generations(&dir, &open).unwrap()[0].1, first);
        assert_eq!(
            current_generation(&dir, &open, "handover-plan").as_deref(),
            Some(first.as_str())
        );
        // A save while the question is closed drops it, with no answer recorded.
        let mut closed = open.clone();
        closed.questions.clear();
        prune(&dir, &closed);
        assert!(Generations::load(&dir).entries.is_empty());
        assert_eq!(current_generation(&dir, &open, "handover-plan"), None);
        // The same question at the same answer count opens again with a new generation.
        let second = generations(&dir, &open).unwrap()[0].1.clone();
        assert_ne!(second, first);
    }

    #[test]
    fn agent_text_shows_controls_as_escapes() {
        assert_eq!(
            escaped("a\u{202E}b\tc\nd\u{1b}"),
            "a\\u{202E}b\\tc\nd\\u{001B}"
        );
    }
}
