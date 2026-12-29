//! Moves an approved run at a step after `plan-approval` and before the certificate onto a newer
//! base of origin's default branch (contract 7.1, "Move an approved run onto a newer base:
//! `adlc-next move`").
//!
//! The owner confirms the move in a terminal. ADLC replays the run's commits on the newer
//! base in a new worktree and leaves the source checkout's files as they are. It checks every
//! input before the first write to run state, and refuses a case that it cannot prove safe.
//! A person-signed `base-move` statement then marks the boundary in the run's chain. The run
//! goes back to `plan-approval`: the owner approves again, `test-first` proves the frozen
//! tests on the newer base, and every later check runs again. A run with no passing
//! `test-first` yet replays all its commits and holds no work back.
//!
//! A journal in the run's state folder makes an interrupted move recoverable: `adlc-next move`
//! undoes a move that signed nothing, and finishes one that signed its statement.

use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, Rebase, RunState, RunStatus, WaitingFor},
};
use adlc_evidence::{
    BASE_MOVE_COMMIT_LIMIT, BASE_MOVE_EVIDENCE, BASE_MOVE_FROZEN_LIMIT, BASE_MOVE_SCHEMA,
    BASE_MOVE_STEP, BaseMoveRecord, FrozenFile, PREDICATE_TYPE, ReplayedCommit, STATEMENT_TYPE,
    Statement, StepResult, Subject, Tool,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The word the owner types to move the run.
pub const CONFIRM_WORD: &str = "move";

/// The first release whose gate knows the `base-move` boundary. A verifier workflow that pins
/// an older release cannot check a moved run.
pub const GATE_SINCE: &str = "0.1.0-alpha.7";

/// The gate source file that a verifier built from the base's own source needs.
pub const GATE_SOURCE: &str = "crates/adlc-gate/src/base_move.rs";

/// The journal of a move in progress, in the run's state folder.
pub const JOURNAL: &str = "move.json";

/// The local ref that keeps the replayed build work until `test-first` passes again.
pub const HELD_PREFIX: &str = "refs/adlc-next/moved/";

/// The approved steps before `build`. A run at one of them can move while no `test-first` has
/// passed: the move replays all its commits and holds no work back.
pub const BEFORE_BUILD: [&str; 2] = ["premortem", "test-first"];

/// The open steps at which an approved run can move: the steps after `plan-approval` and before
/// the certificate. From `build` on, each has a passing `test-first` before it.
pub const STEPS: [&str; 10] = [
    "premortem",
    "test-first",
    "build",
    "static-checks",
    "removal-check",
    "advisory-check",
    "mutation",
    "review",
    "second-opinion",
    "measure",
];

/// Shows the owner what a move does, and reads their answer.
pub trait Confirm {
    /// Shows `text` and returns true only when the owner typed [`CONFIRM_WORD`].
    fn confirm(&mut self, text: &str) -> bool;
}

/// A finished move, in run state (`baseMove`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Moved {
    /// The checkout where the run continues.
    pub worktree: String,
    /// The checkout that held the run before the move. Its files stay as they were.
    pub source: String,
    /// The run base before the move.
    pub from: String,
    /// The run base after the move.
    pub to: String,
    /// The tip of the run branch before the move.
    pub head: String,
    /// The replayed commit of the last freeze, where the branch stays until `test-first`
    /// passes again. Without a freeze before the move, the replayed tip.
    pub boundary: String,
    /// The replayed tip, until ADLC puts the build work back after `test-first`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// Whether the owner's git signer signed the replayed commits.
    pub signed: bool,
    /// The frozen tests that the move kept. Until `test-first` passes again, the run's tests
    /// must stay these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frozen: Vec<FrozenFile>,
    /// The `base-move` statement commit.
    pub statement: String,
    /// The move time, in Unix milliseconds.
    pub at: u64,
}

/// The journal of a move: written before the replay, removed after run state holds the move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    /// `replaying` until the statement is signed, then `signed`.
    phase: String,
    run: String,
    branch: String,
    worktree: String,
    source: String,
    record: Option<BaseMoveRecord>,
    statement: Option<String>,
}

/// The facts that a move checked before it asks the owner. The owner confirms these facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub run: String,
    pub branch: String,
    pub from: String,
    pub to: String,
    pub head: String,
    /// The commit of the last passing `test-first`, or `None` before the first one.
    pub test_first: Option<String>,
    pub commits: Vec<String>,
    pub frozen: Vec<FrozenFile>,
    /// Whether the last passing `test-first` holds a person's approved no-test proof.
    pub no_test_proof: bool,
    pub signed: bool,
    pub tracking: String,
    pub remote_branch: Option<String>,
    pub verifier: String,
    pub approval: usize,
    pub chain_tip: Option<String>,
    /// Whether the newer base changes `.adlc/config.json`.
    pub config: bool,
    /// The run's signals and steps, derived again on the newer base.
    pub signals: Vec<String>,
    pub steps: Vec<String>,
    pub steps_changed: bool,
}

fn refuse(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(12)]
}

const RESTART: &str = "Ask the owner to stop this run with the `confirm` action, kind `stop`, then call start <request> for a new run on the current default branch.";

fn git_refusal(code: &'static str, what: &str, out: &std::process::Output, next: &str) -> Refusal {
    refuse(
        code,
        format!(
            "git {what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        next,
    )
}

/// Runs trusted git in `dir`: the object reader, or the checkout writer that keeps the
/// person's identity and signing settings and runs no clone hook or filter.
fn trusted(dir: &Path, args: &[&str], write: bool) -> Result<std::process::Output, Refusal> {
    let command = if write {
        adlc_evidence::git_checkout_command(dir)
    } else {
        adlc_evidence::git_read_command(dir)
    };
    let mut command = command.map_err(|e| refuse("trusted-git", e.message, e.next))?;
    command.args(args);
    adlc_evidence::git_output(&mut command, &[]).map_err(|e| {
        refuse(
            "trusted-git",
            format!("Cannot run git {}: {e}.", args[0]),
            "Check that git runs from the trusted PATH, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )
    })
}

/// The trimmed output of a git read that must succeed.
fn read(dir: &Path, args: &[&str]) -> Result<String, Refusal> {
    let out = trusted(dir, args, false)?;
    if !out.status.success() {
        return Err(git_refusal(
            "move-read",
            args[0],
            &out,
            "Check the repository with git status, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn commit_of(dir: &Path, reference: &str) -> Result<Option<String>, Refusal> {
    let reference = format!("{reference}^{{commit}}");
    if let Some(commit) = adlc_evidence::batched_rev(dir, &reference) {
        return Ok(Some(commit));
    }
    let out = trusted(
        dir,
        &[
            "rev-parse",
            "--verify",
            "-q",
            "--end-of-options",
            &reference,
        ],
        false,
    )?;
    Ok(out
        .status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|oid| !oid.is_empty()))
}

/// Whether `ancestor` is an ancestor of `descendant`. Inside a request, the answer for two
/// commit ids that git already printed is kept ([`adlc_evidence::reuse_ancestry`]).
fn is_ancestor(dir: &Path, ancestor: &str, descendant: &str) -> Result<bool, Refusal> {
    adlc_evidence::reuse_ancestry(dir, ancestor, descendant, || {
        Ok(trusted(
            dir,
            &["merge-base", "--is-ancestor", ancestor, descendant],
            false,
        )?
        .status
        .success())
    })
}

/// The statements of the run's chain, checked, with their commits.
fn chain(top: &Path, run: &str) -> Result<Vec<(String, Statement)>, Refusal> {
    adlc_evidence::checked_chain(top, run)
        .map_err(|e| refuse("evidence", e.message, e.next))?
        .into_iter()
        .map(|(commit, bytes)| {
            serde_json::from_slice(&bytes)
                .map(|statement| (commit, statement))
                .map_err(|e| {
                    refuse(
                        "evidence",
                        format!("Cannot read a statement of the run's chain: {e}."),
                        "Restore the original certificate ref, then try again.",
                    )
                })
        })
        .collect()
}

/// Whether `statement` holds a `no-test-proof` evidence entry of kind `approved` or `off`: a
/// person's approved `- No new test:` reason (contract §6, "No new test"), or test-first off
/// (contract §6, "Test-first: off"). Neither freezes a test. An entry that ADLC cannot read
/// counts as none.
fn approved_no_test(top: &Path, run: &str, statement: &Statement) -> bool {
    let [entry] = statement
        .predicate
        .evidence
        .iter()
        .filter(|entry| entry.name == "no-test-proof")
        .collect::<Vec<_>>()[..]
    else {
        return false;
    };
    adlc_evidence::read_evidence(top, run, entry)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|record| {
            record["schema"] == crate::build_steps::NO_TEST_PROOF_SCHEMA
                && (record["kind"] == crate::build_steps::NO_TEST_APPROVED
                    || record["kind"] == crate::build_steps::NO_TEST_OFF)
        })
}

/// The statements after the last `base-move` statement: the ones that count for the run now.
fn current(chain: &[(String, Statement)]) -> &[(String, Statement)] {
    &chain[adlc_evidence::after_base_move(chain.iter().map(|(_, s)| s.predicate.step.as_str()))..]
}

/// The subject commit of the last passing `test-first` statement that counts now.
pub(crate) fn last_freeze(top: &Path, run: &str) -> Result<Option<String>, Refusal> {
    let chain = chain(top, run)?;
    Ok(current(&chain)
        .iter()
        .rfind(|(_, s)| s.predicate.step == "test-first" && s.predicate.result == StepResult::Pass)
        .and_then(|(_, s)| s.subject.first())
        .map(|subject| subject.digest.git_commit.clone()))
}

/// The paths under a `.adlc` folder that differ between two bases, as `rebase` lists them. The
/// root config does not count: the move derives the run's signals and steps from it again, and
/// the owner approves the plan again. The folders of other runs and the living specs do not
/// count either.
fn changed_rules(top: &Path, from: &str, to: &str, folder: &str) -> Result<Vec<String>, Refusal> {
    let out = read(
        top,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            from,
            to,
            "--",
        ],
    )?;
    let own = format!(".adlc/changes/{folder}/");
    Ok(out
        .split('\0')
        .filter(|path| !path.is_empty())
        .filter(|path| path.split('/').any(|part| part == ".adlc"))
        .filter(|path| *path != CONFIG)
        .filter(|path| !path.starts_with(".adlc/changes/") || path.starts_with(&own))
        .filter(|path| !adlc_signals::living_spec(path))
        .map(str::to_owned)
        .collect())
}

/// The repository config, which a move reads again on the newer base.
const CONFIG: &str = ".adlc/config.json";

/// Whether the root config differs between two bases.
fn config_changed(top: &Path, from: &str, to: &str) -> Result<bool, Refusal> {
    let out = trusted(
        top,
        &["diff", "--quiet", "--no-ext-diff", from, to, "--", CONFIG],
        false,
    )?;
    match out.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(git_refusal(
            "move-read",
            "diff",
            &out,
            "Check the repository with git status, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )),
    }
}

/// The tests that the freeze at `commit` froze, as the gate derives them, with their blobs.
fn frozen_at(top: &Path, from: &str, commit: &str) -> Result<Vec<FrozenFile>, Refusal> {
    let config = crate::signals::commit_config(top, from, "base commit")?;
    let text = config.as_deref().map(String::from_utf8_lossy);
    let data = adlc_packs::test_data::TestData::from_config(text.as_deref())
        .map_err(|e| refuse("config", e.message, e.next))?;
    let diff = adlc_signals::diff_between(top, from, commit).map_err(|e| {
        refuse(
            "move-read",
            format!("Cannot read the tests of test-first: {e}."),
            "Check the repository with git status, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )
    })?;
    let globs = adlc_packs::steps::may_write_test_first();
    let mut paths: Vec<String> = diff
        .files
        .iter()
        .filter(|f| f.status != adlc_signals::Status::Deleted)
        .filter(|f| {
            globs.iter().any(|g| adlc_paths::glob::matches(g, &f.path))
                || data.covers(&f.path)
                || data.is_test(&f.path)
        })
        .map(|f| f.path.clone())
        .collect();
    paths.sort();
    let blobs = adlc_evidence::regular_blobs(top, commit, &paths)
        .map_err(|e| refuse("move-read", e.message, e.next))?;
    Ok(blobs
        .into_iter()
        .map(|(path, blob)| FrozenFile { path, blob })
        .collect())
}

/// Whether a verifier workflow text runs `adlc-next verify`.
fn runs_verify(text: &str) -> bool {
    text.contains("adlc-next") && text.contains("verify --base")
}

/// The release that a verifier workflow pins in `ADLC_NEXT_VERSION`, if any.
fn pinned_release(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.trim().strip_prefix("ADLC_NEXT_VERSION:")?.trim();
        let value = value.trim_matches(|c| c == '\'' || c == '"');
        (!value.is_empty()).then(|| value.to_owned())
    })
}

/// How the verifier workflow `text` at the newer base runs the gate, and whether that gate
/// knows the `base-move` boundary. `has_source` says whether the base holds [`GATE_SOURCE`].
pub(crate) fn verifier_of(text: &str, has_source: bool) -> Result<String, String> {
    if let Some(version) = pinned_release(text) {
        return match crate::writer::compare_versions(&version, GATE_SINCE) {
            Some(std::cmp::Ordering::Less) | None => Err(format!(
                "pins adlc-next {version}, older than {GATE_SINCE}, whose gate cannot check a moved run"
            )),
            Some(_) => Ok(format!("adlc-next {version}")),
        };
    }
    if text.contains("cargo build") && text.contains("--bin adlc-next") {
        return if has_source {
            Ok("adlc-next built from the base's own source".into())
        } else {
            Err("builds adlc-next from a base whose gate cannot check a moved run".into())
        };
    }
    Err("runs an adlc-next whose version ADLC cannot read".into())
}

/// Checks that a newer base whose gate enforces runs a gate that can check a moved run. A gate
/// in warn or off mode never fails a pull request, so a move cannot weaken it.
fn verifier(top: &Path, to: &str) -> Result<String, Refusal> {
    let next = "Ask the owner to make the default branch run adlc-next verify of a release that knows moves as a required check. Then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move, or stop the run and start a new one.";
    let policy = adlc_gate::policy::BasePolicy::read(top, to, None).map_err(|e| {
        refuse(
            "move-verifier",
            format!(
                "Cannot read the gate policy of the newer base {}: {}",
                short(to),
                e.message
            ),
            next,
        )
    })?;
    let mode = match policy.mode {
        adlc_gate::Mode::Enforce => None,
        adlc_gate::Mode::Warn => Some("warn"),
        adlc_gate::Mode::Off => Some("off"),
    };
    if let Some(mode) = mode {
        return Ok(format!(
            "not required: the gate of the newer base is in {mode} mode and does not fail a pull request"
        ));
    }
    let listing = trusted(
        top,
        &[
            "ls-tree",
            "-z",
            "--name-only",
            to,
            "--",
            ".github/workflows/",
        ],
        false,
    )?;
    let has_source = trusted(
        top,
        &["cat-file", "-e", &format!("{to}:{GATE_SOURCE}")],
        false,
    )?
    .status
    .success();
    let mut found = Vec::new();
    for path in String::from_utf8_lossy(&listing.stdout)
        .split('\0')
        .filter(|path| path.ends_with(".yml") || path.ends_with(".yaml"))
    {
        let out = trusted(top, &["cat-file", "blob", &format!("{to}:{path}")], false)?;
        if !out.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if !runs_verify(&text) {
            continue;
        }
        match verifier_of(&text, has_source) {
            Ok(found_one) => found.push(format!("{found_one} in {path}")),
            Err(why) => {
                return Err(refuse(
                    "move-verifier",
                    format!("The verifier workflow {path} of the newer base {why}."),
                    next,
                ));
            }
        }
    }
    if found.is_empty() {
        return Err(refuse(
            "move-verifier",
            format!(
                "The newer base {} has no workflow that runs adlc-next verify.",
                short(to)
            ),
            next,
        ));
    }
    Ok(found.join(", "))
}

/// Whether the owner's git signs commits: a replayed commit of a signed commit, or a person who
/// signs every commit.
pub(crate) fn signs(top: &Path, commits: &[String]) -> Result<bool, Refusal> {
    for commit in commits {
        if adlc_evidence::has_signature(top, commit)
            .map_err(|e| refuse("move-read", e.message, e.next))?
        {
            return Ok(true);
        }
    }
    let out = trusted(top, &["config", "--bool", "commit.gpgSign"], false)?;
    Ok(String::from_utf8_lossy(&out.stdout).trim() == "true")
}

/// Checks that the run can move, before any write. With `fetch`, it fetches origin's default
/// branch into its tracking ref first; without it, it reads the tracking ref as it is.
pub(crate) fn prepare(
    repo: &Repo,
    dir: &Path,
    st: &RunState,
    fetch: bool,
) -> Result<Plan, Refusal> {
    if st.status != RunStatus::Open {
        return Err(refuse(
            "run-closed",
            format!("Run {} is no longer open.", st.run),
            "Call start <request> to begin a new run.",
        ));
    }
    if st.eval {
        return Err(refuse(
            "move-eval",
            format!("Run {} is an eval run; a person cannot move it.", st.run),
            "Stop the eval and start it again on the current default branch.",
        ));
    }
    if st.retroactive.is_some() {
        return Err(refuse(
            "rebase-retroactive",
            "A retroactive run proves its commits against their recorded merge-base, so it cannot move onto a newer base.",
            crate::rebase::RETROACTIVE_RESTART_NEXT,
        ));
    }
    let step = state::step_id(dir, st.open).unwrap_or_default();
    if !STEPS.contains(&step.as_str()) {
        return Err(refuse(
            "move-step",
            format!(
                "Run {} is at step `{step}`. After approval, only a run at a step before the certificate can move onto a newer base.",
                st.run
            ),
            "Call rebase at plan, questions or plan-approval. After approval, the owner can move the run with confirm kind move until the certificate.",
        ));
    }
    if st.base_move.as_ref().is_some_and(|m| m.held.is_some()) {
        return Err(refuse(
            "move-pending",
            "The run's last move still holds its build work until test-first passes again.",
            "Call next and finish plan-approval and test-first on the newer base first.",
        ));
    }
    let Some(branch) = st
        .branch
        .clone()
        .filter(|b| repo.branch.as_deref() == Some(b))
        .or_else(|| {
            crate::branch_rename::is_run_branch(repo, st)
                .then(|| repo.branch.clone())
                .flatten()
        })
    else {
        return Err(refuse(
            "move-branch",
            "This checkout is not on the run's branch.",
            match &st.branch {
                Some(branch) => {
                    format!("Run adlc-next move from the checkout of branch `{branch}`.")
                }
                None => RESTART.to_owned(),
            },
        ));
    };
    if dir.join(JOURNAL).exists() {
        return Err(interrupted(&st.run));
    }
    let chain = chain(&repo.top, &st.run)?;
    let now = current(&chain);
    if now.iter().any(|(_, s)| {
        adlc_evidence::closing(&s.predicate.step)
            || s.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP
    }) {
        return Err(refuse(
            "move-closed",
            "The run's chain holds a certificate, so the run cannot move onto a newer base.",
            "Finish the run, or start a new run for more work.",
        ));
    }
    let passing = |step: &str| {
        now.iter()
            .filter(|(_, s)| s.predicate.step == step && s.predicate.result == StepResult::Pass)
            .collect::<Vec<_>>()
    };
    if passing("plan-approval").is_empty() {
        return Err(refuse(
            "move-not-approved",
            "The run has no plan approval, so it has nothing to carry to a newer base.",
            "Call next to continue the run.",
        ));
    }
    let passes = passing("test-first");
    let test_first = match passes.as_slice() {
        // Before build, no test-first has passed yet: the move holds no work back.
        [] if BEFORE_BUILD.contains(&step.as_str()) => None,
        // A light run has no test-first step: one builder writes its tests and its code at
        // build. Like a run before build, it has no frozen tests, so the move replays all its
        // commits and holds no work back.
        [] if light_run(&repo.top, dir, st)? => None,
        [] => {
            return Err(refuse(
                "move-no-test-first",
                "The run has no passing test-first, so a move cannot prove its tests on the newer base.",
                RESTART,
            ));
        }
        [(_, statement)] => Some((
            statement
                .subject
                .first()
                .map(|subject| subject.digest.git_commit.clone())
                .unwrap_or_default(),
            approved_no_test(&repo.top, &st.run, statement),
        )),
        _ => {
            return Err(refuse(
                "move-test-first-twice",
                "The run passed test-first more than once, so a move cannot tell which tests to keep.",
                RESTART,
            ));
        }
    };
    let (test_first, no_test_proof) = match test_first {
        Some((commit, proof)) => (Some(commit), proof),
        None => (None, false),
    };
    crate::statements::require_clean(
        repo,
        "move",
        (
            "Commit or remove these changes, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
            "Run git update-index --no-skip-worktree / --no-assume-unchanged on them, commit or remove the changes, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        ),
    )?;
    let signals = crate::signals::checked(&repo.top, dir, st)?;
    let Some(from) = signals.base.clone() else {
        return Err(refuse(
            "rebase-no-default",
            "The run has no recorded base, so there is no newer base to move onto.",
            "Call next to continue the run on its base.",
        ));
    };
    let head = crate::statements::head(repo)?;
    match &test_first {
        Some(test_first) => {
            if !is_ancestor(&repo.top, test_first, &head)?
                || !is_ancestor(&repo.top, &from, test_first)?
            {
                return Err(by_hand(repo, &branch, test_first)?);
            }
        }
        None => {
            if !is_ancestor(&repo.top, &from, &head)? {
                return Err(refuse(
                    "rebase-by-hand",
                    format!(
                        "The run branch `{branch}` no longer holds the run base {}. A rebase or reset by hand moved it, and the run's recorded base and signed evidence do not follow such a move.",
                        short(&from)
                    ),
                    RESTART,
                ));
            }
        }
    }
    let merges = read(
        &repo.top,
        &["rev-list", "--merges", &format!("{from}..{head}"), "--"],
    )?;
    if !merges.is_empty() {
        return Err(refuse(
            "move-merge",
            "The run branch holds a merge commit, so a replay cannot prove that it keeps the change.",
            RESTART,
        ));
    }
    let commits: Vec<String> = read(
        &repo.top,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            &format!("{from}..{head}"),
            "--",
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect();
    if commits.is_empty() || commits.len() > BASE_MOVE_COMMIT_LIMIT {
        return Err(refuse(
            "move-too-many",
            format!(
                "The run branch has {} commits past its base; a move replays from 1 to {BASE_MOVE_COMMIT_LIMIT}.",
                commits.len()
            ),
            RESTART,
        ));
    }
    let frozen = match &test_first {
        Some(test_first) => frozen_at(&repo.top, &from, test_first)?,
        None => Vec::new(),
    };
    // A test-first that passed with a person's approved no-test proof froze no test: the
    // move keeps none, and test-first proves the same reason again on the newer base.
    if test_first.is_some()
        && ((frozen.is_empty() && !no_test_proof) || frozen.len() > BASE_MOVE_FROZEN_LIMIT)
    {
        return Err(refuse(
            "move-no-test-first",
            "The run's test-first commit holds no test file that the move can keep, or too many.",
            RESTART,
        ));
    }
    let default = match &signals.base_ref {
        Some(base_ref) if crate::publication::has_origin(repo)? => {
            crate::signals::default_branch(&repo.top, base_ref)?
        }
        _ => None,
    };
    let Some((tracking, remote)) = default else {
        return Err(refuse(
            "rebase-no-default",
            "The run base does not come from origin's default branch, so there is no newer base to move onto.",
            "Call next to continue the run on its base.",
        ));
    };
    if fetch {
        let refspec = format!("{remote}:{tracking}");
        let fetched = trusted(
            &repo.top,
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-recurse-submodules",
                "origin",
                &refspec,
            ],
            true,
        )?;
        if !fetched.status.success() {
            return Err(git_refusal(
                "rebase-fetch",
                "fetch",
                &fetched,
                "Check the network and origin's default branch, then try again.",
            ));
        }
    }
    let to = commit_of(&repo.top, &tracking)?.ok_or_else(|| {
        refuse(
            "rebase-fetch",
            format!("{tracking} names no commit."),
            "Check origin's default branch, then try again.",
        )
    })?;
    if to == from {
        return Err(refuse(
            "move-current",
            format!(
                "The run base {} is already the tip of {tracking}. Nothing can move.",
                short(&from)
            ),
            "Call next to continue the run.",
        ));
    }
    if !is_ancestor(&repo.top, &from, &to)? {
        return Err(refuse(
            "rebase-not-forward",
            format!(
                "The tip {} of {tracking} does not contain the run base {}.",
                short(&to),
                short(&from)
            ),
            RESTART,
        ));
    }
    let rules = changed_rules(&repo.top, &from, &to, st.folder())?;
    if !rules.is_empty() {
        let listed: Vec<&str> = rules.iter().map(String::as_str).collect();
        return Err(refuse(
            "rebase-rules-changed",
            format!(
                "The newer base changes the run's config, rules or proof inputs: {}. An approved run keeps them.",
                crate::statements::list_paths(&listed)
            ),
            RESTART,
        ));
    }
    let config = config_changed(&repo.top, &from, &to)?;
    // The run goes back to plan-approval, so its signals and steps follow the newer base's
    // rules, as `rebase` derives them. The steps up to the open step must stay the same.
    let table = crate::cli_support::step_table()?;
    let (signals, steps_changed) =
        crate::signals::rederive_at(&repo.top, dir, st, &table, None, &from, &to)?;
    let verifier = verifier(&repo.top, &to)?;
    let signed = signs(&repo.top, &commits)?;
    if signed {
        adlc_evidence::signing_programs(&repo.top).map_err(crate::signing::evidence_error)?;
    }
    let approval = (0..st.open)
        .rev()
        .find(|index| state::step_id(dir, *index).as_deref() == Some("plan-approval"))
        .ok_or_else(|| {
            refuse(
                "move-not-approved",
                "The run's steps hold no plan-approval before build.",
                RESTART,
            )
        })?;
    Ok(Plan {
        run: st.run.clone(),
        remote_branch: commit_of(&repo.top, &format!("refs/remotes/origin/{branch}"))?,
        branch,
        from,
        to,
        head,
        test_first,
        commits,
        frozen,
        no_test_proof,
        signed,
        tracking,
        verifier,
        approval,
        chain_tip: chain.last().map(|(commit, _)| commit.clone()),
        config,
        signals: signals.signals.ids(),
        steps: signals.derived.steps.clone(),
        steps_changed,
    })
}

/// Whether the run is a light run, whose verified steps hold no `test-first`: one builder
/// writes its tests and its code at `build` (contract §7.1, "Move an approved run onto a newer
/// base").
fn light_run(top: &Path, dir: &Path, st: &RunState) -> Result<bool, Refusal> {
    let signals = crate::signals::checked(top, dir, st)?;
    Ok(signals.derived.size == "light"
        && !signals
            .derived
            .steps
            .iter()
            .any(|step| step == "test-first"))
}

/// The refusal of a run whose branch no longer holds its last freeze: a rebase or reset by
/// hand. It names a commit of the branch's reflog that still holds the freeze, when there is one.
pub(crate) fn by_hand(repo: &Repo, branch: &str, freeze: &str) -> Result<Refusal, Refusal> {
    let log = trusted(
        &repo.top,
        &[
            "log",
            "-g",
            "--format=%H",
            &format!("refs/heads/{branch}"),
            "--",
        ],
        false,
    )?;
    let mut restore = None;
    for commit in String::from_utf8_lossy(&log.stdout).lines() {
        if is_ancestor(&repo.top, freeze, commit)? {
            restore = Some(commit.to_owned());
            break;
        }
    }
    Ok(refuse(
        "rebase-by-hand",
        format!(
            "The run branch `{branch}` no longer holds the commit {} that holds the run's test-first tests. A rebase or reset by hand moved it, and the run's recorded base and signed evidence do not follow such a move.",
            short(freeze)
        ),
        match restore {
            Some(commit) => format!(
                "Ask the owner to put the branch back with `git reset --keep {commit}` in this checkout. Then the owner moves the run onto the newer base on ADLC's page in an OpenCode chat (confirm kind move), or with adlc-next move in a terminal."
            ),
            None => RESTART.to_owned(),
        },
    ))
}

fn interrupted(run: &str) -> Refusal {
    refuse(
        "move-interrupted",
        format!("A move of run {run} onto a newer base stopped before it finished."),
        "Ask the owner to confirm kind move on ADLC's page in an OpenCode chat, or to run adlc-next move in a terminal. It finishes a move that signed its statement, and undoes one that did not.",
    )
}

/// The refusal of the agent's `rebase` at an approved step before the certificate: the checks
/// passed, and only the owner can move an approved run.
pub(crate) fn agent_rebase(repo: &Repo, dir: &Path, st: &RunState) -> Refusal {
    match prepare(repo, dir, st, true) {
        Ok(plan) => refuse(
            "rebase-needs-owner",
            format!(
                "Run {} can move from {} onto {}, the tip of {}, but it has a signed plan approval and committed work. Only the owner can move it.",
                st.run,
                short(&plan.from),
                short(&plan.to),
                plan.tracking
            ),
            format!(
                "Do not stop the run. Call confirm with kind move, params.run `{}` and a short reason, and follow the reply's instruction to ask the owner. The owner confirms on ADLC's page, or runs `adlc-next move` in a terminal in {}. The move replays the run's {} commits in a new worktree, and the run asks for plan approval again there.",
                st.run,
                repo.top.display(),
                plan.commits.len()
            ),
        ),
        Err(refusal) => refusal,
    }
}

/// Checks a run operation of the agent against the run's last move, and against a rebase by
/// hand. `status` and the read verbs do not call it.
pub(crate) fn check_run(repo: &Repo, dir: &Path, st: &RunState) -> Result<(), Refusal> {
    if st.status != RunStatus::Open || st.eval {
        return Ok(());
    }
    if dir.join(JOURNAL).exists() {
        return Err(interrupted(&st.run));
    }
    if let Some(moved) = &st.base_move
        && !same_folder(&repo.top, Path::new(&moved.worktree))
    {
        return Err(wrong_checkout(&st.run, moved));
    }
    if st.retroactive.is_some() {
        return Ok(());
    }
    let Some(branch) = st
        .branch
        .as_deref()
        .filter(|b| repo.branch.as_deref() == Some(*b))
    else {
        return Ok(());
    };
    let Some(freeze) = last_freeze(&repo.top, &st.run)? else {
        return Ok(());
    };
    let head = crate::statements::head(repo)?;
    if commit_of(&repo.top, &freeze)?.is_some() && is_ancestor(&repo.top, &freeze, &head)? {
        return Ok(());
    }
    Err(by_hand(repo, branch, &freeze)?)
}

/// The refusal for a checkout that an open run left in a move: the source checkout, whose HEAD
/// the move detached. `None` when no open run moved away from this checkout.
pub(crate) fn moved_from(repo: &Repo) -> Option<Refusal> {
    let runs = std::fs::read_dir(state::runs_dir(&repo.common_dir)).ok()?;
    runs.flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| crate::ids::is_ticket_id(name))
        .filter_map(|name| state::load(&repo.common_dir, &name).ok())
        .filter(|st| st.status == RunStatus::Open)
        .find_map(|st| {
            let moved = st.base_move.as_ref()?;
            same_folder(&repo.top, Path::new(&moved.source)).then(|| wrong_checkout(&st.run, moved))
        })
}

fn wrong_checkout(run: &str, moved: &Moved) -> Refusal {
    refuse(
        "move-wrong-checkout",
        format!(
            "Run {run} moved onto a newer base and continues in {}, not in this checkout.",
            moved.worktree
        ),
        format!(
            "Continue the run in {}. Do not write to this checkout for the run; ask the owner to reconcile any change made here after the move.",
            moved.worktree
        ),
    )
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The main checkout of the clone whose shared git folder is `common_dir`.
fn main_checkout(common_dir: &Path) -> PathBuf {
    common_dir
        .parent()
        .map_or_else(|| common_dir.to_path_buf(), Path::to_path_buf)
}

/// The first free `<checkout>.worktrees/move-<n>` folder beside the main checkout.
fn worktree_path(common_dir: &Path) -> PathBuf {
    let main = main_checkout(common_dir);
    let name = main
        .file_name()
        .map_or_else(|| "repo".into(), |name| name.to_string_lossy().into_owned());
    let parent = main
        .parent()
        .map_or_else(|| main.clone(), Path::to_path_buf);
    let folder = parent.join(format!("{name}.worktrees"));
    (1..)
        .map(|n| folder.join(format!("move-{n}")))
        .find(|path| !path.exists())
        .expect("a free folder exists")
}

fn prompt(plan: &Plan, source: &Path, worktree: &Path) -> String {
    let signing = if plan.signed {
        "Your git signer signs each replayed commit, because the run's commits or your settings are signed. A signing failure stops the move; ADLC never falls back to unsigned commits."
    } else {
        "The replayed commits stay unsigned, as the run's commits are."
    };
    format!(
        "Move run {} onto a newer base\n\
         Branch: {}\n\
         Base: {} -> {} (the tip of {})\n\
         Commits to replay: {}\n\
         New worktree: {}\n\
         Verifier: {}\n\n\
         Before you confirm:\n\
         1. Stop every agent, editor and older adlc-next process that writes to {}. Do not start an older adlc-next on this run again.\n\
         2. ADLC replays the commits on the newer base in the new worktree. The source checkout keeps its files, with HEAD detached at {}. A later write there stays there and needs your reconciliation.\n\
         3. {}\n\
         4. When the gate of the default branch enforces, the verifier above is a required check. The branch rules are yours to keep.\n\n\
         After the move, you approve the plan again, test-first proves the run's tests on the newer base, and every later check runs again.{}",
        plan.run,
        plan.branch,
        short(&plan.from),
        short(&plan.to),
        plan.tracking,
        plan.commits.len(),
        worktree.display(),
        plan.verifier,
        source.display(),
        short(&plan.head),
        signing,
        rules_text(plan),
    )
}

/// What the move says about the newer base's config and the run's steps there.
fn rules_text(plan: &Plan) -> String {
    let mut text = String::new();
    if plan.config {
        text.push_str(" The newer base changes .adlc/config.json. The run's checks read that config after the move.");
    }
    if plan.steps_changed {
        text.push_str(&format!(
            " On the newer base, the run's signals are {} and its steps are {}.",
            if plan.signals.is_empty() {
                "none".to_owned()
            } else {
                plan.signals.join(", ")
            },
            plan.steps.join(", ")
        ));
    }
    text
}

fn save_journal(dir: &Path, journal: &Journal) -> Result<(), Refusal> {
    let bytes = serde_json::to_vec(journal).expect("the journal is JSON");
    adlc_evidence::write_atomic(&dir.join(JOURNAL), &bytes).map_err(|e| {
        refuse(
            "state-io",
            format!("Cannot save the move journal: {e}."),
            "Make the run folder writable, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )
    })
}

fn load_journal(dir: &Path) -> Result<Option<Journal>, Refusal> {
    match std::fs::read(dir.join(JOURNAL)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            refuse(
                "state-unreadable",
                format!("The move journal is not readable: {e}."),
                "Do not edit the file by hand. Ask the owner to stop the run and start a new one.",
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(refuse(
            "state-io",
            format!("Cannot read the move journal: {e}."),
            "Make the run folder readable, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )),
    }
}

fn remove_journal(dir: &Path) -> Result<(), Refusal> {
    match std::fs::remove_file(dir.join(JOURNAL)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(refuse(
            "state-io",
            format!("Cannot remove the move journal: {e}."),
            "Make the run folder writable, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )),
    }
}

/// Removes a worktree that this move created, with its files. Best effort.
fn drop_worktree(top: &Path, worktree: &Path) {
    let path = worktree.to_string_lossy();
    let _ = trusted(top, &["worktree", "remove", "--force", &path], true);
    let _ = std::fs::remove_dir_all(worktree);
    let _ = trusted(top, &["worktree", "prune"], true);
}

/// Replays `commits` one by one in `worktree`, which is at the newer base. Returns each
/// commit's replay.
fn replay(
    worktree: &Path,
    commits: &[String],
    signed: bool,
) -> Result<Vec<ReplayedCommit>, Refusal> {
    let mut replayed = Vec::new();
    for commit in commits {
        let sign = if signed { "-S" } else { "--no-gpg-sign" };
        let out = trusted(
            worktree,
            &[
                "-c",
                "rerere.enabled=false",
                "cherry-pick",
                "--allow-empty-message",
                "--no-rerere-autoupdate",
                sign,
                commit,
            ],
            true,
        )?;
        if !out.status.success() {
            let _ = trusted(worktree, &["cherry-pick", "--abort"], true);
            let detail = format!(
                "{} {}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
            let signing = signed && detail.contains("sign");
            return Err(refuse(
                if signing {
                    "move-signing"
                } else {
                    "move-conflict"
                },
                format!(
                    "The replay of commit {} on the newer base failed: {}",
                    short(commit),
                    detail.trim()
                ),
                if signing {
                    "Fix your git signing setup so that `git commit -S` works, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move. ADLC never replays signed work unsigned."
                } else {
                    RESTART
                },
            ));
        }
        replayed.push(ReplayedCommit {
            from: commit.clone(),
            to: read(worktree, &["rev-parse", "HEAD"])?,
        });
    }
    Ok(replayed)
}

/// Checks that the replay kept the change: the same patch, the same run folder and the same
/// frozen tests.
fn check_replay(top: &Path, plan: &Plan, record: &BaseMoveRecord) -> Result<(), Refusal> {
    let changed = |why: &str| {
        refuse(
            "move-conflict",
            format!("The replay on the newer base {why}."),
            RESTART,
        )
    };
    let before = adlc_evidence::subject(
        top,
        &plan.head,
        Some(adlc_evidence::Change {
            base: &plan.from,
            run: &plan.run,
        }),
    )
    .map_err(crate::signing::evidence_error)?;
    let after = adlc_evidence::subject(
        top,
        &record.moved,
        Some(adlc_evidence::Change {
            base: &plan.to,
            run: &plan.run,
        }),
    )
    .map_err(crate::signing::evidence_error)?;
    // Before the first test-first, the run's commits can hold only its planning folder, which
    // has no patch id; the folder check below compares it.
    if (before.patch_id.is_none() && plan.test_first.is_some()) || before.patch_id != after.patch_id
    {
        return Err(changed("changed the run's change: its patch id differs"));
    }
    let run_folder = crate::state::folder_at(top, &plan.run);
    let folder = |commit: &str| -> Result<Option<String>, Refusal> {
        commit_of(top, commit)?;
        let out = trusted(
            top,
            &[
                "rev-parse",
                "-q",
                "--verify",
                &format!("{commit}:.adlc/changes/{run_folder}"),
            ],
            false,
        )?;
        Ok(out
            .status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()))
    };
    if folder(&plan.head)? != folder(&record.moved)? {
        return Err(changed("changed the run's planning folder"));
    }
    let paths: Vec<String> = plan.frozen.iter().map(|f| f.path.clone()).collect();
    let blobs = adlc_evidence::regular_blobs(top, &record.boundary, &paths)
        .map_err(|e| refuse("move-read", e.message, e.next))?;
    if plan
        .frozen
        .iter()
        .any(|file| blobs.get(&file.path) != Some(&file.blob))
    {
        return Err(changed("changed a test of test-first"));
    }
    Ok(())
}

fn statement(
    top: &Path,
    run: &str,
    to: &str,
    evidence: adlc_evidence::EvidenceRef,
) -> Result<Statement, Refusal> {
    Ok(Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: adlc_evidence::subject(top, to, None)
                .map_err(crate::signing::evidence_error)?,
        }],
        predicate: adlc_evidence::Predicate {
            eval: false,
            ticket: run.into(),
            step: BASE_MOVE_STEP.into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![evidence],
            tool: Tool::this_build(),
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    })
}

/// What [`run`] would ask the owner in `cwd` for `run_id`: the text of the move, or `None` when
/// an interrupted move is pending, which [`run`] finishes or undoes without asking. Writes
/// nothing.
pub(crate) fn preview(cwd: &Path, run_id: &str) -> Result<Option<String>, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let st = crate::feedback::select(&repo.common_dir, repo.branch.as_deref(), Some(run_id))?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if load_journal(&dir)?.is_some() {
        return Ok(None);
    }
    let plan = prepare(&repo, &dir, &st, true).map_err(Refusal::for_owner)?;
    Ok(Some(prompt(
        &plan,
        &repo.top,
        &worktree_path(&repo.common_dir),
    )))
}

/// The digest of the journal of an interrupted move of `run_id`, or `None` when no move is
/// pending. It reads no branch, so it works from any checkout of the repository.
pub(crate) fn journal_digest(repo: &Repo, run_id: &str) -> Result<Option<String>, Refusal> {
    let dir = state::run_dir(&repo.common_dir, run_id);
    Ok(load_journal(&dir)?.as_ref().map(digest_of))
}

fn digest_of(journal: &Journal) -> String {
    adlc_evidence::sha256(&serde_json::to_vec(journal).expect("the journal is JSON"))
}

fn stale_move() -> Refusal {
    refuse(
        "move-stale",
        "The run, its branch, origin's default branch or a pending move changed after you read the move, so nothing moved.",
        "Read the move again: request a new confirmation with kind move, or run adlc-next move.",
    )
    .for_owner()
}

/// Moves the selected run onto the newest commit of origin's default branch, after the owner
/// confirms. A pending journal makes it finish or undo an interrupted move instead.
pub fn run(cwd: &Path, run_id: Option<&str>, confirm: &mut dyn Confirm) -> Result<Value, Refusal> {
    run_checked(cwd, run_id, confirm, None, &mut || Ok(()))
}

/// [`run`] for ADLC's page. `journal` is the journal that the page showed: `Some(None)` for
/// no pending move, `Some(Some(digest))` for an interrupted move. Another state refuses
/// `move-stale`. `check` runs under the run lock, before the first write.
pub(crate) fn run_checked(
    cwd: &Path,
    run_id: Option<&str>,
    confirm: &mut dyn Confirm,
    journal: Option<Option<&str>>,
    check: &mut dyn FnMut() -> Result<(), Refusal>,
) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let st = crate::feedback::select(&repo.common_dir, repo.branch.as_deref(), run_id)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if let Some(found) = load_journal(&dir)? {
        if journal.is_some_and(|shown| shown != Some(digest_of(&found).as_str())) {
            return Err(stale_move());
        }
        return recover(&repo, &dir, journal.flatten(), check);
    }
    if matches!(journal, Some(Some(_))) {
        return Err(stale_move());
    }
    let plan = prepare(&repo, &dir, &st, true).map_err(Refusal::for_owner)?;
    let worktree = worktree_path(&repo.common_dir);
    if !confirm.confirm(&prompt(&plan, &repo.top, &worktree)) {
        return Err(refuse(
            "move-cancelled",
            format!("Run {} did not move.", st.run),
            "Run adlc-next move again when you decide to move the run.",
        )
        .for_owner());
    }
    let _lock = state::lock(&dir)?;
    let mut st = state::load(&repo.common_dir, &st.run)?;
    crate::branch_rename::sync(&repo, &dir, &mut st).map_err(Refusal::for_owner)?;
    // Under the lock, the facts that the owner confirmed must still hold.
    if prepare(&repo, &dir, &st, false).map_err(Refusal::for_owner)? != plan {
        return Err(refuse(
            "move-stale",
            "The run, its branch or origin's default branch changed after you read the move, so nothing moved.",
            "Run adlc-next move again to read the current state.",
        )
        .for_owner());
    }
    // A move that another process started meanwhile left its journal: this move does not act.
    if load_journal(&dir)?.is_some() {
        return Err(stale_move());
    }
    check()?;
    let mut journal = Journal {
        phase: "replaying".into(),
        run: plan.run.clone(),
        branch: plan.branch.clone(),
        worktree: worktree.to_string_lossy().into_owned(),
        source: repo.top.to_string_lossy().into_owned(),
        record: None,
        statement: None,
    };
    save_journal(&dir, &journal)?;
    let undo = |refusal: Refusal| {
        drop_worktree(&repo.top, &worktree);
        let _ = remove_journal(&dir);
        refusal.for_owner()
    };
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            undo(refuse(
                "move-worktree",
                format!("Cannot create {}: {e}.", parent.display()),
                "Make the folder beside the main checkout writable, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
            ))
        })?;
    }
    let path = worktree.to_string_lossy().into_owned();
    let added = trusted(
        &repo.top,
        &["worktree", "add", "--quiet", "--detach", &path, &plan.to],
        true,
    )
    .map_err(undo)?;
    if !added.status.success() {
        return Err(undo(git_refusal(
            "move-worktree",
            "worktree add",
            &added,
            "Check git worktree list and the folder beside the main checkout, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move.",
        )));
    }
    let commits = replay(&worktree, &plan.commits, plan.signed).map_err(undo)?;
    let moved = commits.last().map(|c| c.to.clone()).unwrap_or_default();
    // Without a test-first before the move, the branch takes all the replayed commits.
    let boundary = match &plan.test_first {
        Some(test_first) => commits
            .iter()
            .find(|c| &c.from == test_first)
            .map(|c| c.to.clone())
            .unwrap_or_default(),
        None => moved.clone(),
    };
    let record = BaseMoveRecord {
        schema: BASE_MOVE_SCHEMA.into(),
        from: plan.from.clone(),
        to: plan.to.clone(),
        head: plan.head.clone(),
        moved,
        test_first: plan.test_first.clone(),
        boundary,
        frozen: plan.frozen.clone(),
        no_test_proof: plan.no_test_proof,
        commits,
        signed: plan.signed,
    };
    if let Some(why) = record.shape_problem() {
        return Err(undo(refuse(
            "move-conflict",
            format!("The move record {why}."),
            RESTART,
        )));
    }
    check_replay(&repo.top, &plan, &record).map_err(undo)?;
    journal.record = Some(record.clone());
    save_journal(&dir, &journal).map_err(undo)?;
    // The last step that can still be undone: the signed boundary.
    let bytes = serde_json::to_vec(&record).expect("the move record is JSON");
    let evidence =
        crate::statements::structured_evidence(&repo.top, &plan.run, BASE_MOVE_EVIDENCE, &bytes)
            .map_err(undo)?;
    let signer = crate::signing::for_person(&repo, &st).map_err(undo)?.signer;
    let commit = adlc_evidence::append_base_move(
        &repo.top,
        &plan.run,
        statement(&repo.top, &plan.run, &plan.to, evidence).map_err(undo)?,
        &signer,
    )
    .map_err(|e| undo(crate::signing::evidence_error(e)))?;
    journal.phase = "signed".into();
    journal.statement = Some(commit);
    save_journal(&dir, &journal)?;
    finish(&repo, &dir, &journal, Some(plan.approval))
}

/// Finishes or undoes an interrupted move. It reads the journal under the run lock. `expected`
/// is the digest that the page showed, if any.
fn recover(
    repo: &Repo,
    dir: &Path,
    expected: Option<&str>,
    check: &mut dyn FnMut() -> Result<(), Refusal>,
) -> Result<Value, Refusal> {
    let _lock = state::lock(dir)?;
    let journal = load_journal(dir)?.ok_or_else(stale_move)?;
    if expected.is_some_and(|expected| expected != digest_of(&journal)) {
        return Err(stale_move());
    }
    check()?;
    if journal.phase == "signed" {
        let st = state::load(&repo.common_dir, &journal.run)?;
        let approval = (0..st.open)
            .rev()
            .find(|index| state::step_id(dir, *index).as_deref() == Some("plan-approval"));
        let mut reply = finish(repo, dir, &journal, approval)?;
        reply["recovered"] = json!("finished");
        return Ok(reply);
    }
    // Nothing was signed: the run state and the branch never changed.
    drop_worktree(&repo.top, Path::new(&journal.worktree));
    remove_journal(dir)?;
    Ok(json!({
        "ok": true,
        "run": journal.run,
        "moved": false,
        "recovered": "undone",
        "next": "The interrupted move signed nothing, so ADLC removed its worktree. To move the run, the owner confirms kind move on ADLC's page again, or runs adlc-next move.",
    }))
}

/// The local half of a move, after its statement is signed: the held ref, the checkouts, the
/// branch and the run state. Each part checks what it finds, so a second call after a stop
/// continues where the first one stopped.
fn finish(
    repo: &Repo,
    dir: &Path,
    journal: &Journal,
    approval: Option<usize>,
) -> Result<Value, Refusal> {
    let record = journal
        .record
        .clone()
        .ok_or_else(|| interrupted(&journal.run))?;
    let statement = journal
        .statement
        .clone()
        .ok_or_else(|| interrupted(&journal.run))?;
    let source = Path::new(&journal.source);
    let worktree = Path::new(&journal.worktree);
    let branch_ref = format!("refs/heads/{}", journal.branch);
    let held_ref = format!("{HELD_PREFIX}{}", journal.run);
    let stuck = |what: &str| {
        refuse(
            "move-interrupted",
            format!("The move of run {} cannot finish: {what}.", journal.run),
            "Check git worktree list and the run branch, then move the run again on ADLC's page in an OpenCode chat (confirm kind move) or with adlc-next move. If the branch moved by hand, ask for help before you stop the run.",
        )
        .for_owner()
    };
    // Keep the replayed build work until test-first passes again. A move before the first
    // test-first holds nothing back.
    let holds = record.test_first.is_some();
    if holds {
        let out = trusted(&repo.top, &["update-ref", &held_ref, &record.moved], true)?;
        if !out.status.success() {
            return Err(stuck("ADLC cannot keep the replayed work"));
        }
    }
    // The source checkout keeps its files and index; only its HEAD leaves the branch.
    let symbolic = trusted(source, &["symbolic-ref", "-q", "HEAD"], false)?;
    if String::from_utf8_lossy(&symbolic.stdout).trim() == branch_ref {
        let out = trusted(
            source,
            &["update-ref", "--no-deref", "HEAD", &record.head],
            true,
        )?;
        if !out.status.success() {
            return Err(stuck("the source checkout's HEAD cannot leave the branch"));
        }
    }
    let tip = commit_of(&repo.top, &branch_ref)?;
    if tip.as_deref() == Some(record.head.as_str()) {
        let out = trusted(
            &repo.top,
            &["update-ref", &branch_ref, &record.boundary, &record.head],
            true,
        )?;
        if !out.status.success() {
            return Err(stuck("the run branch cannot move"));
        }
    } else if tip.as_deref() != Some(record.boundary.as_str())
        && tip
            .as_deref()
            .is_none_or(|tip| !is_ancestor(&repo.top, &record.boundary, tip).unwrap_or(false))
    {
        return Err(stuck("the run branch moved during the move"));
    }
    let symbolic = trusted(worktree, &["symbolic-ref", "-q", "HEAD"], false)?;
    if String::from_utf8_lossy(&symbolic.stdout).trim() != branch_ref {
        let out = trusted(
            worktree,
            &["checkout", "--quiet", &journal.branch, "--"],
            true,
        )?;
        if !out.status.success() {
            return Err(stuck("the new worktree cannot check out the run branch"));
        }
    }
    let mut st = state::load(&repo.common_dir, &journal.run)?;
    if st.base_move.as_ref().map(|m| m.statement.as_str()) != Some(statement.as_str()) {
        let at = crate::engine::now_millis();
        let tree = Repo {
            top: worktree.to_path_buf(),
            common_dir: repo.common_dir.clone(),
            branch: Some(journal.branch.clone()),
        };
        // The signals and steps follow the newer base's rules, as `prepare` checked them.
        let table = crate::cli_support::step_table()?;
        let (signals, steps_changed) = crate::signals::rederive_at(
            &tree.top,
            dir,
            &st,
            &table,
            None,
            &record.from,
            &record.to,
        )?;
        crate::signals::move_base(&tree.top, dir, &mut st, &record.to, &signals)?;
        // The run goes back before test-first, so the first freeze no longer holds.
        adlc_packs::test_record::thaw(dir).map_err(|e| refuse("state-io", e.message, e.next))?;
        let open = approval.ok_or_else(|| stuck("the run has no plan-approval step"))?;
        let step = state::step_id(dir, st.open).unwrap_or_default();
        st.rebases.push(Rebase {
            from: record.from.clone(),
            to: record.to.clone(),
            step,
            at,
            by: Some("owner".into()),
        });
        st.open = open;
        st.waiting_for = WaitingFor::Agent;
        st.questions.clear();
        st.team_review_skip = None;
        st.counted_refusal = None;
        st.retried = None;
        st.build_fix_scope = None;
        st.build_failure_ms = 0;
        let _ = std::fs::remove_file(dir.join(crate::base_tests::FILE));
        let _ = std::fs::remove_file(dir.join(crate::base_ci::FILE));
        let _ = adlc_packs::base_failures::clear_known(dir);
        st.planning_dirty = None;
        st.minimal_head = None;
        st.minimal_head_advanced = false;
        st.builder = None;
        st.builder_step = None;
        st.planner = None;
        st.flail.clear();
        st.tried.clear();
        st.rerun_failures.clear();
        st.setup_refusals.clear();
        st.auto_retried.clear();
        st.rounds.clear();
        st.waits.clear();
        st.plan_problems.clear();
        st.shown_questions.clear();
        // Results of the steps after approval belong to the old base: every later step runs
        // again on the newer one.
        st.follow_ups.clear();
        st.related_tests.retain(|index, _| *index < open);
        st.base_move = Some(Moved {
            worktree: journal.worktree.clone(),
            source: journal.source.clone(),
            from: record.from.clone(),
            to: record.to.clone(),
            head: record.head.clone(),
            boundary: record.boundary.clone(),
            held: holds.then(|| record.moved.clone()),
            signed: record.signed,
            frozen: record.frozen.clone(),
            statement: statement.clone(),
            at,
        });
        crate::dispatch_state::clear_at_open(dir, st.open)
            .map_err(|e| crate::engine::state_io(dir, &e))?;
        state::save_atomic(dir, &st).map_err(|e| crate::engine::state_io(dir, &e))?;
        state::append_log(
            dir,
            &json!({"ts": at, "event": "base-move", "from": record.from, "to": record.to,
                    "head": record.head, "boundary": record.boundary, "moved": record.moved,
                    "commits": record.commits.len(), "signed": record.signed,
                    "statement": statement, "worktree": journal.worktree,
                    "source": journal.source, "stepsChanged": steps_changed,
                    "steps": signals.derived.steps, "signals": signals.signals.ids()}),
        )
        .map_err(|e| crate::engine::state_io(dir, &e))?;
    }
    remove_journal(dir)?;
    let push = commit_of(&repo.top, &format!("refs/remotes/origin/{}", journal.branch))?.map(|remote| {
        format!(
            "Origin's `{0}` still holds the commits before the move. ADLC never forces it. When you are ready, replace it with `git push --force-with-lease=refs/heads/{0}:{remote} origin refs/heads/{0}` from {1}.",
            journal.branch, journal.worktree
        )
    });
    let command = crate::worktree::open_command(worktree, "", crate::worktree::harness())
        .map(|(command, _)| command);
    Ok(json!({
        "ok": true,
        "run": journal.run,
        "moved": true,
        "from": record.from,
        "to": record.to,
        "worktree": journal.worktree,
        "boundary": record.boundary,
        "commits": record.commits.len(),
        "signed": record.signed,
        "statement": statement,
        "command": command,
        "push": push,
        "next": format!(
            "Continue the run in {} with /adlc-next. The run asks for plan approval again, then test-first proves the run's tests on the newer base{}. Do not continue the run in {}, and do not start an older adlc-next on it.",
            journal.worktree,
            if holds {
                "; ADLC puts the build work back when it passes"
            } else {
                ""
            },
            journal.source
        ),
    }))
}

/// After `test-first` passes again on the newer base, puts the held build work back on the run
/// branch. Returns a notice for the reply, or `None` when the run holds no work.
pub(crate) fn restore_work(repo: &Repo, st: &mut RunState) -> Option<String> {
    let moved = st.base_move.clone()?;
    let held = moved.held.clone()?;
    let result = (|| -> Result<usize, Refusal> {
        let head = crate::statements::head(repo)?;
        let commits: Vec<String> = read(
            &repo.top,
            &[
                "rev-list",
                "--reverse",
                "--topo-order",
                &format!("{}..{held}", moved.boundary),
                "--",
            ],
        )?
        .lines()
        .map(str::to_owned)
        .collect();
        if head == moved.boundary {
            let out = trusted(&repo.top, &["reset", "--quiet", "--keep", &held], true)?;
            if !out.status.success() {
                return Err(git_refusal("move-restore", "reset --keep", &out, ""));
            }
        } else {
            replay(&repo.top, &commits, moved.signed)?;
        }
        Ok(commits.len())
    })();
    match result {
        Ok(count) => {
            let _ = trusted(
                &repo.top,
                &["update-ref", "-d", &format!("{HELD_PREFIX}{}", st.run)],
                true,
            );
            if let Some(moved) = &mut st.base_move {
                moved.held = None;
            }
            Some(format!(
                "test-first passed on the newer base, so ADLC put back the run's build work: {count} commits."
            ))
        }
        Err(refusal) => Some(format!(
            "test-first passed on the newer base, but ADLC could not put back the run's build work: {} The work stays at {held} (ref {HELD_PREFIX}{}). Ask the owner to cherry-pick {}..{held} onto the branch, or redo the work in build.",
            refusal.message, st.run, moved.boundary
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_approved_run_can_move_at_each_step_before_the_certificate() {
        // Every open step after plan-approval and before the certificate can move.
        for step in STEPS {
            assert!(STEPS.contains(&step), "{step}");
        }
        // (step, whether the owner can move a run that is at it)
        for (step, movable) in [
            ("plan-approval", false),
            ("certificate", false),
            ("pull-request", false),
        ] {
            assert_eq!(STEPS.contains(&step), movable, "{step}");
        }
    }

    /// A run at each open step before the certificate can move onto the newer base of origin's
    /// main. The rule is checked in the engine's crate, without a whole run for each step.
    #[test]
    fn an_approved_run_prepares_a_move_at_each_open_step() {
        use adlc_signals::{PracticeSignal, Signal, SignalId, Source};
        use sha2::{Digest, Sha256};
        let scratch = crate::testutil::temp_repo("base-move-each-open-step");
        let top = scratch.path.clone();
        let git = |args: &[&str]| {
            crate::testutil::git(&top, args)
                .unwrap_or_else(|e| panic!("git {args:?}: {e}"))
                .trim()
                .to_owned()
        };
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "gate": {"mode": "warn"},
                "signing": {"mode": "unsigned"}
            })
            .to_string(),
        )
        .unwrap();
        git(&["add", "--", ".adlc/config.json"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--no-gpg-sign",
            "-m",
            "Base",
        ]);
        let base = git(&["rev-parse", "HEAD"]);
        let remote = top.join(".git/remote.git");
        git(&[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ]);
        git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&["push", "--quiet", "origin", "HEAD:refs/heads/main"]);
        git(&["update-ref", "refs/remotes/origin/main", &base]);
        git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        git(&["checkout", "-q", "-b", "change"]);
        let engine = crate::engine::Engine::new(top.clone(), crate::steps::builtin());
        let started = engine.handle(&json!({
            "op": "start",
            "session": "move-test",
            "request": "Make the answer return forty-two",
        }));
        assert_eq!(started["ok"], true, "{started}");
        let run_id = started["run"]
            .as_str()
            .unwrap_or_else(|| panic!("{started}"))
            .to_owned();
        std::fs::write(top.join("README.md"), "Run work\n").unwrap();
        git(&["add", "--", "README.md"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--no-gpg-sign",
            "-m",
            "Run work",
        ]);
        let repo = crate::git::discover(&top).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, &run_id);
        let mut state = crate::state::load(&repo.common_dir, &run_id).unwrap();
        state.questions.clear();
        state.answers.clear();
        state.waiting_for = WaitingFor::Agent;
        let table = crate::steps::builtin();

        // Add the signals that schedule every open step, including one practice that measures.
        let mut saved = crate::signals::load(&dir).unwrap().unwrap();
        saved.signals.merge([
            Signal {
                id: SignalId::BehaviorChange,
                from: Source::Request,
                reason: "synthetic behavior change".into(),
            },
            Signal {
                id: SignalId::UnclearRequest,
                from: Source::Request,
                reason: "synthetic unclear request".into(),
            },
            Signal {
                id: SignalId::TrustRootChange,
                from: Source::Request,
                reason: "synthetic trust root".into(),
            },
            Signal {
                id: SignalId::Removal,
                from: Source::Request,
                reason: "synthetic removal".into(),
            },
            Signal {
                id: SignalId::DependencyChange,
                from: Source::Request,
                reason: "synthetic dependency change".into(),
            },
        ]);
        let mut practice = PracticeSignal::new(
            "repository/sample/proof",
            Source::Request,
            "synthetic practice",
        )
        .unwrap();
        practice.measure = true;
        saved.signals.merge_practice([practice]);
        saved.derived = adlc_signals::steps::derive(&saved.signals, &table.ids());
        for step in STEPS {
            assert!(
                saved.derived.steps.contains(&step.to_string()),
                "{step}: {}",
                saved.derived.steps.join(", ")
            );
        }
        let bytes = serde_json::to_vec(&saved).unwrap();
        std::fs::write(dir.join("signals.json"), &bytes).unwrap();
        state.signals_sha256 = Some(adlc_evidence::lower_hex(&Sha256::digest(&bytes)));
        crate::state::save_atomic(&dir, &state).unwrap();

        // A synthetic statement of `step` at the current HEAD.
        let statement = |step: &str, result: StepResult| -> Statement {
            let digest = adlc_evidence::subject(&top, "HEAD", None).unwrap();
            Statement {
                _type: STATEMENT_TYPE.into(),
                subject: vec![Subject {
                    name: "change".into(),
                    digest,
                }],
                predicate_type: PREDICATE_TYPE.into(),
                predicate: adlc_evidence::Predicate {
                    ticket: run_id.clone(),
                    step: step.into(),
                    eval: false,
                    result,
                    signals: vec![],
                    reviewers: vec![],
                    missing_capabilities: vec![],
                    evidence: vec![],
                    tool: Tool {
                        version: "0.0.0".into(),
                        policy: None,
                        build: None,
                    },
                    previous: None,
                    time: "2026-01-01T00:00:00Z".into(),
                },
            }
        };
        adlc_evidence::append_local(
            &top,
            &run_id,
            statement("plan-approval", StepResult::Pass),
            &adlc_evidence::Signer::Unsigned,
        )
        .unwrap();
        // Make origin's main one commit newer than the run base.
        let tree = format!("{base}^{{tree}}");
        let newer = git(&[
            "-c",
            "user.name=Upstream",
            "-c",
            "user.email=upstream@example.test",
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-m",
            "Upstream change",
        ]);
        git(&["update-ref", "refs/remotes/origin/main", &newer]);

        for step in STEPS {
            if step == "build" {
                // From build on, a passing test-first and its frozen test precede the open step.
                std::fs::create_dir_all(top.join("tests")).unwrap();
                std::fs::write(
                    top.join("tests/expected.rs"),
                    "#[test]\nfn answer() { assert_eq!(42, 42); }\n",
                )
                .unwrap();
                git(&["add", "--", "tests/expected.rs"]);
                git(&[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "commit",
                    "--no-gpg-sign",
                    "-m",
                    "Add test",
                ]);
                adlc_evidence::append_local(
                    &top,
                    &run_id,
                    statement("test-first", StepResult::Pass),
                    &adlc_evidence::Signer::Unsigned,
                )
                .unwrap();
                for done in ["mutation", "review"] {
                    adlc_evidence::append_local(
                        &top,
                        &run_id,
                        statement(done, StepResult::Pass),
                        &adlc_evidence::Signer::Unsigned,
                    )
                    .unwrap();
                }
            }
            let index = saved
                .derived
                .steps
                .iter()
                .position(|id| id == step)
                .unwrap();
            let state_path = dir.join("state.json");
            let mut state: RunState =
                serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
            state.open = index;
            std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
            let plan = prepare(&repo, &dir, &state, false)
                .unwrap_or_else(|refusal| panic!("{step}: {}", refusal.to_json()));
            assert_eq!(plan.from, base, "{step}");
            assert_eq!(plan.to, newer, "{step}");
            assert!(!plan.commits.is_empty(), "{step}");
            assert_eq!(
                plan.test_first.is_some(),
                !matches!(step, "premortem" | "test-first"),
                "{step}"
            );
        }
    }

    #[test]
    fn verifier_workflows() {
        for (name, text, has_source, compatible) in [
            (
                "new release",
                "ADLC_NEXT_VERSION: '0.1.0-alpha.7'\n\"$X/adlc-next\" verify --base",
                false,
                true,
            ),
            (
                "later release",
                "ADLC_NEXT_VERSION: \"0.2.0\"\nadlc-next verify --base",
                false,
                true,
            ),
            (
                "old release",
                "ADLC_NEXT_VERSION: '0.1.0-alpha.6'\nadlc-next verify --base",
                true,
                false,
            ),
            (
                "unreadable release",
                "ADLC_NEXT_VERSION: 'latest'\nadlc-next verify --base",
                true,
                false,
            ),
            (
                "source build with the gate source",
                "cargo build --locked -p adlc-next --bin adlc-next\n\"$T/adlc-next\" verify --base",
                true,
                true,
            ),
            (
                "source build without it",
                "cargo build --locked -p adlc-next --bin adlc-next\nadlc-next verify --base",
                false,
                false,
            ),
            ("unknown runner", "adlc-next verify --base", true, false),
        ] {
            assert!(runs_verify(text), "{name}");
            assert_eq!(verifier_of(text, has_source).is_ok(), compatible, "{name}");
        }
        assert!(!runs_verify("cargo test"));
    }
}
