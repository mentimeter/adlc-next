//! Build-step logic. The workflow engine calls these only for `done`.
use crate::{
    PackError, changes,
    command::{self, Exit, Kind, Limits},
    config, manifest, setup,
    static_commands::{Resolver, Source},
    test_record::{self, Record},
};
use adlc_ticket::{program::Lookup, spec, ticket};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};

// Hard limit shared by every command in a step check, including mutation, when the
// repository config sets no `test.budgetSeconds`. ADLC sends the adapter a reply
// limit of the run's budget plus a margin for output draining, state checks and the
// refusal (contract §7.3).
pub const STEP_BUDGET: Duration = Duration::from_secs(1500);
/// The step budget of the run in `run_dir`: `test.budgetSeconds` of the config at the run
/// base, so a change cannot raise its own limit. Without a readable run base, or with a
/// base config that the reader refuses, it is [`STEP_BUDGET`].
pub fn step_budget(top: &Path, run_dir: &Path) -> Duration {
    changes::config_base(run_dir)
        .and_then(|base| config::step_budget(top, Some(&base)))
        .unwrap_or(STEP_BUDGET)
}
/// The time that failed `build` checks may add up to before ADLC asks the owner
/// (contract §6, "Build failure: the owner after the time limit"). It is
/// `test.ownerAfterSeconds` of the config at the run base, or the step budget when absent.
pub fn owner_after_seconds(top: &Path, run_dir: &Path) -> Duration {
    changes::config_base(run_dir)
        .and_then(|base| config::owner_after_seconds(top, Some(&base)))
        .unwrap_or_else(|_| step_budget(top, run_dir))
}
/// The trace cause of a `build` failure that repeats on an unchanged tree after the failed
/// tests alone failed again. ADLC asks the owner at once (contract §6, "`build`: the
/// named failed tests first on a retry").
pub const UNCHANGED_FAILURE_CAUSE: &str = "test-failed-on-unchanged-tree";
/// The trace cause of failed `build` checks whose time adds up to more than
/// `test.ownerAfterSeconds`. ADLC asks the owner at once (contract §6, "Build failure:
/// the owner after the time limit").
pub const OWNER_AFTER_CAUSE: &str = "build-owner-after-seconds";
pub struct Retroactive {
    pub head: String,
    pub intent_source: String,
    /// The approved spec marks extra work `Not built yet:`, so tests changed after `head` must
    /// fail at `head` (contract §6, "`base-proof`: Run C"). True when ADLC cannot tell.
    pub extra_work: bool,
    /// The new test files that the approved plan names under `### Test plan`.
    pub repair_tests: Vec<String>,
    /// The existing test files that the approved plan adds a test to under `## Changed tests`,
    /// where `B..H` did not change them.
    pub repair_edits: Vec<String>,
    /// The person approved a preserved-behaviour no-new-test plan. Run A alone records the
    /// preserved-behaviour proof kind (contract §6, "`base-proof`").
    pub preserved_behaviour: bool,
}

/// The run file of the passing check results of the last `build` or `static-checks` check.
pub const CHECK_RESULTS_FILE: &str = "check-results.json";

/// One passing check command and the test identities that it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResultRun {
    pub id: String,
    pub command: String,
    pub cwd: String,
    pub tests: Vec<String>,
}

/// One slow Appendix check that the build put off to the final tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredCheck {
    pub number: usize,
    pub command: String,
    pub reason: String,
}

/// A passing check result together with the verified inputs that it ran on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResults {
    pub tree: String,
    pub config_digest: String,
    pub binary_version: String,
    pub env_policy: String,
    pub snapshot: serde_json::Value,
    pub runs: Vec<CheckResultRun>,
    pub deferred: Vec<DeferredCheck>,
}

/// The environment policy of check commands: they inherit ADLC's environment.
pub const ENV_POLICY: &str = "inherited";

/// The digest of the run's frozen config, or an empty string when it cannot be read.
pub fn config_digest(top: &Path, run_dir: &Path) -> String {
    config::run_config_text(top, run_dir)
        .ok()
        .flatten()
        .map(|text| adlc_evidence::sha256(text.as_bytes()))
        .unwrap_or_default()
}

/// Whether a stored passing result still applies to the current tree and inputs.
pub fn reuse_valid(ctx: &Ctx, reuse: &CheckResults) -> bool {
    reuse.binary_version == crate::binary_version()
        && reuse.env_policy == ENV_POLICY
        && reuse.config_digest == config_digest(ctx.top, ctx.run_dir)
        && crate::changes::snapshot(ctx.top, ctx.run_dir).is_ok_and(|snapshot| {
            crate::changes::without_run_data(ctx.folder, &snapshot)
                == crate::changes::without_run_data(ctx.folder, &reuse.snapshot)
        })
}

/// Stamps the checked git tree into the passing check-results record, when the record is
/// for `step`. The statement recorder supplies the tree it already resolved, so no extra
/// repository read is needed.
pub fn stamp_check_results_tree(run_dir: &Path, step: &str, tree: &str) {
    let path = run_dir.join(CHECK_RESULTS_FILE);
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return;
    };
    if value["step"] != step || value["schema"] != "adlc.check-results/1" {
        return;
    }
    value["tree"] = serde_json::json!(tree);
    let _ = adlc_evidence::write_atomic(&path, format!("{value}\n").as_bytes());
}

/// Saves the passing check runs with their verified inputs. Best effort: a write failure
/// only costs a rerun.
fn save_check_results(
    ctx: &Ctx,
    step: &str,
    tree: &str,
    snapshot: &serde_json::Value,
    runs: &[CheckResultRun],
    deferred: &[DeferredCheck],
) {
    let path = ctx.run_dir.join(CHECK_RESULTS_FILE);
    let record = serde_json::json!({
        "schema": "adlc.check-results/1",
        "step": step,
        "tree": tree,
        "configDigest": config_digest(ctx.top, ctx.run_dir),
        "binaryVersion": crate::binary_version(),
        "envPolicy": ENV_POLICY,
        "snapshot": snapshot,
        "runs": runs.iter().map(|run| serde_json::json!({
            "id": run.id,
            "command": run.command,
            "cwd": run.cwd,
            "tests": run.tests,
        })).collect::<Vec<_>>(),
        "deferred": deferred.iter().map(|check| serde_json::json!({
            "check": check.number,
            "command": check.command,
            "reason": check.reason,
        })).collect::<Vec<_>>(),
    });
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = std::fs::remove_file(path);
    }
}

/// Loads the run folder's passing check-results record, when it holds one for a build or
/// static-checks run. The caller validates its inputs against the current tree and config.
pub fn load_check_results(run_dir: &Path) -> Option<CheckResults> {
    let bytes = std::fs::read(run_dir.join(CHECK_RESULTS_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let step = value["step"]
        .as_str()
        .filter(|step| matches!(*step, "build" | "static-checks"))?;
    let tree = value["tree"].as_str()?;
    parse_check_results(&bytes, step, tree)
}

/// The deferred-checks evidence bytes of `step` for `tree`, or `None` when no check was put
/// off. Only a deferred check adds this evidence to a statement.
pub fn statement_deferred_checks(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<Vec<u8>>, PackError> {
    let bytes = match std::fs::read(run_dir.join(CHECK_RESULTS_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(PackError::new(
                format!("Cannot read {CHECK_RESULTS_FILE}: {error}."),
                format!("Call done to rerun {step}."),
            ));
        }
    };
    let Some(record) = parse_check_results(&bytes, step, tree) else {
        return Ok(None);
    };
    if record.deferred.is_empty() {
        return Ok(None);
    }
    let checks: Vec<serde_json::Value> = record
        .deferred
        .iter()
        .map(|check| {
            serde_json::json!({
                "check": check.number,
                "command": check.command,
                "reason": check.reason,
            })
        })
        .collect();
    let record = serde_json::json!({
        "schema": "adlc.deferred-checks/1",
        "step": step,
        "tree": tree,
        "checks": checks,
    });
    serde_json::to_vec(&record).map(Some).map_err(|error| {
        PackError::new(
            format!("Cannot encode deferred checks: {error}."),
            "Call done again.",
        )
    })
}

/// Parses a stored check-results record for `tree`, which must also match `step`.
pub fn parse_check_results(bytes: &[u8], step: &str, tree: &str) -> Option<CheckResults> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if value["schema"] != "adlc.check-results/1"
        || value["step"] != step
        || !value["tree"]
            .as_str()
            .is_some_and(|stored| stored.eq_ignore_ascii_case(tree))
    {
        return None;
    }
    let runs = value["runs"]
        .as_array()?
        .iter()
        .map(|run| {
            Some(CheckResultRun {
                id: run["id"].as_str()?.to_owned(),
                command: run["command"].as_str()?.to_owned(),
                cwd: run["cwd"].as_str().unwrap_or(".").to_owned(),
                tests: run["tests"]
                    .as_array()
                    .map(|tests| {
                        tests
                            .iter()
                            .filter_map(|test| test.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let deferred = value["deferred"]
        .as_array()
        .map(|deferred| {
            deferred
                .iter()
                .filter_map(|check| {
                    Some(DeferredCheck {
                        number: usize::try_from(check["check"].as_u64()?).ok()?,
                        command: check["command"].as_str()?.to_owned(),
                        reason: check["reason"].as_str().unwrap_or("slow").to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CheckResults {
        tree: value["tree"].as_str()?.to_owned(),
        config_digest: value["configDigest"].as_str()?.to_owned(),
        binary_version: value["binaryVersion"].as_str()?.to_owned(),
        env_policy: value["envPolicy"].as_str()?.to_owned(),
        snapshot: value.get("snapshot")?.clone(),
        runs,
        deferred,
    })
}
pub struct Ctx<'a> {
    pub top: &'a Path,
    pub run: &'a str,
    /// The name of the run's folder under `.adlc/changes/` (contract §2, "Run folders").
    pub folder: &'a str,
    pub run_dir: &'a Path,
    pub deadline: Instant,
    /// The run may require tests even when its saved planning ticket did not.
    /// False retains ticket-based requirements; it never waives them.
    pub tests_required: bool,
    /// ADLC checked the person-approved config-only base-proof exception.
    /// This is recomputed from the chain and committed trees for each check.
    pub config_only_no_test: bool,
    /// Subject commit of the last passing test-first or base-proof statement.
    pub frozen_at: Option<String>,
    /// Run start checked against ADLC's saved signal baseline.
    pub frozen_base: Option<String>,
    /// Last passing build tree (or checked minimal refresh); for mutation, the
    /// last passing static-checks tree, falling back to the build tree.
    pub built_tree: Option<String>,
    /// Starting head and intent source from ADLC's sealed ticket.
    pub retroactive: Option<Retroactive>,
    /// The proof file and registry globs of the practices of the run base's packs. Mutation
    /// does not mutate these files (contract §5, "Paths that change no behavior").
    pub verification: Vec<String>,
    /// The verified passing results of the last passing build statement on this tree and
    /// config. A failure is never here (contract §6, "Check results evidence").
    pub reuse: Option<CheckResults>,
    /// A review step with a fixer comes after this build, so slow checks that prove no new
    /// work can run once on the final tree (contract §6, "`build`: slow checks at the end").
    pub later_review: bool,
    /// The feedback round's baseline for test selection and `ADLC_TEST_BASE`. `None` uses
    /// the run base (contract §6, "Round scope").
    pub round_base: Option<String>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    NotReady {
        message: String,
        next: String,
    },
    Setup {
        message: String,
        next: String,
    },
    Progressed {
        message: String,
        next: String,
    },
    Refused {
        code: &'static str,
        message: String,
        next: String,
    },
}

/// Read the diagnostic record. Statements must use `statement_replaced_checks` instead.
pub fn replaced_checks(run_dir: &Path) -> Result<Vec<serde_json::Value>, PackError> {
    let error = |message| {
        PackError::new(
            format!("Cannot read static-checks.json: {message}."),
            "Call done to rerun static checks.",
        )
    };
    let bytes =
        std::fs::read(run_dir.join("static-checks.json")).map_err(|e| error(e.to_string()))?;
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(&bytes).map_err(|e| error(e.to_string()))?;
    if entries.iter().any(|entry| {
        entry.as_object().is_none_or(|object| object.len() != 2)
            || ["check", "command"].iter().any(|key| {
                entry[key]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
            })
    }) {
        return Err(error("Expected nonempty check and command strings".into()));
    }
    Ok(entries)
}

/// Rebuild statement evidence from the run's config, base and tree, never the diagnostic record.
pub fn statement_replaced_checks(
    top: &Path,
    run_dir: &Path,
) -> Result<Vec<serde_json::Value>, PackError> {
    let base = changes::base(run_dir)?;
    let files = changes::changed_files_in(top, run_dir, &base)?;
    let mut plan = static_check_plan(top, run_dir, &base, &files, false)?;
    plan.checks
        .extend(repository_check_commands(top, &files, &plan.repository));
    let cover_checks: Vec<CoverCheck> = plan
        .checks
        .iter()
        .filter_map(|check| command_cover_check(check, &plan.repository))
        .collect();
    let edges = cover_edges(&cover_checks);
    let skipped = skipped_keys(&cover_checks, &edges);
    plan.replaced.retain(|entry| {
        entry["check"]
            .as_str()
            .is_none_or(|key| !skipped.contains(key))
    });
    Ok(plan.replaced)
}

/// Check the sealed ticket.
pub fn verify_ticket(ctx: &Ctx) -> Result<(), PackError> {
    test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)
}

/// Scope evidence from selected checks in this process. `None` means that the selected
/// static check did not run a build, and must not claim that a test command ran.
type SelectedScopeRecord = (PathBuf, Option<(String, serde_json::Value)>);
type RelatedTestsRecord = (PathBuf, String, String, serde_json::Value);
static CHECKED_SELECTED_SCOPE: std::sync::Mutex<Vec<SelectedScopeRecord>> =
    std::sync::Mutex::new(Vec::new());
static CHECKED_RELATED_TESTS: std::sync::Mutex<Vec<RelatedTestsRecord>> =
    std::sync::Mutex::new(Vec::new());
/// The resolved `test.selection: "auto"` of the last check of a step, by run folder.
static CHECKED_TEST_SELECTION: std::sync::Mutex<Vec<(PathBuf, String, String, serde_json::Value)>> =
    std::sync::Mutex::new(Vec::new());

/// The test commands that a later step ran from build's related selection, by run folder
/// and step, for the run record (contract §7.2, "The run record").
static STEP_TESTS: std::sync::Mutex<Vec<(PathBuf, String, serde_json::Value)>> =
    std::sync::Mutex::new(Vec::new());

/// Keep the step-tests record of `step` until ADLC takes it after the step passes.
pub(crate) fn remember_step_tests(run_dir: &Path, step: &str, value: serde_json::Value) {
    let mut records = STEP_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    records.retain(|(dir, _, _)| dir != run_dir);
    records.push((run_dir.to_path_buf(), step.to_owned(), value));
}

/// Take the step-tests record that `step` kept in this process, if any.
pub fn take_step_tests(run_dir: &Path, step: &str) -> Option<serde_json::Value> {
    let mut records = STEP_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let at = records
        .iter()
        .position(|(dir, kept, _)| dir == run_dir && kept == step)?;
    Some(records.remove(at).2)
}

fn clear_related_tests(run_dir: &Path) {
    CHECKED_RELATED_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(dir, _, _, _)| dir != run_dir);
    CHECKED_TEST_SELECTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(dir, _, _, _)| dir != run_dir);
}

/// The in-memory selected commands and zero-test warnings of this check. The caller must
/// attach this value to the statement; the run folder is never read as authorization.
pub fn statement_related_tests(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<serde_json::Value>, PackError> {
    let checked = CHECKED_RELATED_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((_, saved_step, saved_tree, value)) =
        checked.iter().find(|(dir, _, _, _)| dir == run_dir)
    else {
        return Ok(None);
    };
    if saved_step != step {
        return Ok(None);
    }
    if !saved_tree.eq_ignore_ascii_case(tree) {
        return Err(PackError::new(
            "The related-test record names another tree.",
            "Run the checks again for the current tree.",
        ));
    }
    Ok(Some(value.clone()))
}

fn remember_test_selection(
    run_dir: &Path,
    step: &str,
    tree: &str,
    mode: crate::auto_selection::Mode,
) {
    let value = crate::auto_selection::record(step, tree, mode);
    let mut records = CHECKED_TEST_SELECTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    records.retain(|(dir, _, _, _)| dir != run_dir);
    records.push((
        run_dir.to_path_buf(),
        step.to_owned(),
        tree.to_owned(),
        value,
    ));
}

/// The resolved mode and reason of this check that set `test.selection: "auto"`. The caller
/// must attach this value to the statement; the run folder is never read as authorization.
pub fn statement_test_selection(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<serde_json::Value>, PackError> {
    let checked = CHECKED_TEST_SELECTION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((_, saved_step, saved_tree, value)) =
        checked.iter().find(|(dir, _, _, _)| dir == run_dir)
    else {
        return Ok(None);
    };
    if saved_step != step {
        return Ok(None);
    }
    if !saved_tree.eq_ignore_ascii_case(tree) {
        return Err(PackError::new(
            "The test-selection record names another tree.",
            "Run the checks again for the current tree.",
        ));
    }
    Ok(Some(value.clone()))
}

fn selected_scope(run_dir: &Path, scope: Option<(String, serde_json::Value)>) {
    let mut checked = CHECKED_SELECTED_SCOPE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    checked.retain(|(dir, _)| dir != run_dir);
    checked.push((run_dir.to_path_buf(), scope));
}

fn clear_selected_scope(run_dir: &Path) {
    CHECKED_SELECTED_SCOPE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(dir, _)| dir != run_dir);
}

/// Rebuild scope evidence from the checked tree and the run's config.
pub fn statement_test_scope(
    top: &Path,
    run_dir: &Path,
) -> Result<Option<serde_json::Value>, PackError> {
    let checked = CHECKED_SELECTED_SCOPE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(dir, _)| dir == run_dir)
        .map(|(_, scope)| scope.clone());
    if let Some(scope) = checked {
        let Some((tree, scope)) = scope else {
            return Ok(None);
        };
        let current = adlc_evidence::subject(top, "HEAD", None)
            .map_err(|error| PackError::new(error.message, error.next))?
            .git_tree;
        if current != tree {
            return Err(PackError::new(
                "The selected test scope names another tree.",
                "Run the build checks again for the current tree.",
            ));
        }
        return Ok(Some(scope));
    }
    let files = changes::changed_files_in(top, run_dir, &changes::base(run_dir)?)?;
    let selected = config::select_test_command(top, config::At::Run(run_dir), &files)?;
    Ok(selected.and_then(|test| test.scope_evidence()))
}
impl From<PackError> for Verdict {
    fn from(e: PackError) -> Self {
        if let Some(cause) = e.cause {
            crate::trace::cause(cause);
        }
        match e.kind {
            crate::ErrorKind::Refusal(code) => Self::Refused {
                code,
                message: e.message,
                next: e.next,
            },
            crate::ErrorKind::Progressed => Self::Progressed {
                message: e.message,
                next: e.next,
            },
            crate::ErrorKind::Setup => Self::Setup {
                message: e.message,
                next: e.next,
            },
            _ => Self::NotReady {
                message: e.message,
                next: e.next,
            },
        }
    }
}
fn verdict(result: Result<(), PackError>) -> Verdict {
    result.map_or_else(Verdict::from, |()| Verdict::Pass)
}
pub(crate) fn change_dir(ctx: &Ctx) -> PathBuf {
    ctx.top.join(".adlc/changes").join(ctx.folder)
}
fn changed(ctx: &Ctx) -> Result<Vec<String>, PackError> {
    changes::changed_files_in(ctx.top, ctx.run_dir, &changes::base(ctx.run_dir)?)
}
pub(crate) fn problems(problems: Vec<adlc_ticket::Problem>) -> PackError {
    PackError::new(
        problems
            .iter()
            .map(|p| format!("{}: {}", p.file, p.message))
            .collect::<Vec<_>>()
            .join("\n"),
        problems
            .iter()
            .map(|p| p.next.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
/// The full log of the command `id` at `step`.
pub(crate) fn log_path(ctx: &Ctx, step: &str, id: &str) -> PathBuf {
    ctx.run_dir
        .join("output")
        .join(step)
        .join(format!("{id}.log"))
}

pub(crate) fn limits(ctx: &Ctx, step: &str, id: &str) -> Result<Limits, PackError> {
    let mut limits = Limits {
        id: id.into(),
        kind: if matches!(step, "static-checks" | "mutation-static-checks") {
            Kind::Static
        } else if matches!(id, "test" | "run-a" | "run-b")
            || id.starts_with("test-")
            || id.starts_with("run-a-")
            || id.starts_with("run-b-")
            || step == "base-proof"
        {
            Kind::Test
        } else if step == "test-first" {
            Kind::Format
        } else if id.starts_with("check-") {
            Kind::Check
        } else {
            Kind::Other
        },
        log: Some(log_path(ctx, step, id)),
        git_config: config::test_git_config(ctx.top, config::At::Run(ctx.run_dir))?,
        ..Limits::default()
    };
    let remaining = ctx
        .deadline
        .saturating_duration_since(adlc_base::clock::now());
    if remaining.is_zero() {
        crate::trace::command(&limits, Duration::ZERO, None);
        return Err(PackError::new(
            "The step time budget ran out; this command was not run.",
            "Reduce the check's runtime or split the change, then call done to retry the checks.",
        )
        .with_cause("budget-exhausted"));
    }
    // A test suite may use the whole step budget; other commands keep their own cap.
    limits.timeout = if limits.kind == Kind::Test {
        remaining
    } else {
        remaining.min(limits.timeout)
    };
    Ok(limits)
}
pub(crate) fn selected_test(
    top: &Path,
    run_dir: &Path,
    files: &[String],
) -> Result<config::SelectedTest, PackError> {
    config::select_test_command(top, config::At::Run(run_dir), files)?.ok_or_else(|| PackError::new(config::MISSING_TEST_COMMAND,
        "Set test.command in .adlc/config.json, for example cargo test --offline, then call done."))
}

/// The test files that the approved plan lists under `## Changed tests` and that still exist.
fn affected_test_paths(ctx: &Ctx) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(change_dir(ctx).join("spec.md")) else {
        return Vec::new();
    };
    let Ok(spec) = spec::parse(&text) else {
        return Vec::new();
    };
    let mut paths: Vec<String> = spec
        .changed_test_paths()
        .into_iter()
        .filter(|path| ctx.top.join(path).is_file())
        .map(str::to_owned)
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// The build selection shared with the review quick rerun: the changed files, the frozen
/// test files and the affected tests of the approved plan (contract §11.1, "Scoped test
/// commands").
fn selected_for_build(
    ctx: &Ctx,
    changed: &[String],
    frozen: &Record,
) -> Result<config::SelectedTest, PackError> {
    let frozen = frozen.existing_paths(ctx.top);
    let affected = affected_test_paths(ctx);
    config::select_shared(
        ctx.top,
        config::At::Run(ctx.run_dir),
        &config::TestSelectionInput {
            changed,
            frozen: &frozen,
            affected: &affected,
        },
    )?
    .ok_or_else(|| {
        PackError::new(
            config::MISSING_TEST_COMMAND,
            "Set test.command in .adlc/config.json, for example cargo test --offline, then call done.",
        )
    })
}

/// The review quick-rerun selection, with the same function as build (contract §11.1,
/// "Quick test rerun after a fix"). With `test.broadTests: "ci"`, it limits each selected
/// command to the tests of the fix diff, the tests of test-first and the affected tests of
/// the plan, as `build` does.
pub fn review_selected(
    ctx: &Ctx,
    changed: &[String],
    at: config::At<'_>,
) -> Result<Option<config::SelectedTest>, PackError> {
    let frozen = Record::at(ctx)?.existing_paths(ctx.top);
    let affected = affected_test_paths(ctx);
    let Some(selected) = config::select_shared(
        ctx.top,
        at,
        &config::TestSelectionInput {
            changed,
            frozen: &frozen,
            affected: &affected,
        },
    )?
    else {
        return Ok(None);
    };
    // A fix of only CI-only files leaves its tests to CI ("Broad tests in CI").
    if selected.selects_nothing() {
        return Ok(None);
    }
    let mut selected = if config::ci_checks(ctx.top, at)?.is_none() {
        selected
    } else {
        let packs = manifest::builtin()?;
        let data = test_data_at_run_base(ctx)?;
        let mut tests: Vec<String> = changed
            .iter()
            .filter(|path| {
                ctx.top.join(path).is_file()
                    && (crate::test_data::is_test_or_data(packs, &data, path)
                        || crate::test_targets::library_test_file(ctx.top, path))
            })
            .cloned()
            .collect();
        for path in frozen.iter().chain(&affected) {
            if !tests.contains(path) {
                tests.push(path.clone());
            }
        }
        tests.sort();
        let data_files: Vec<String> = tests
            .iter()
            .filter(|path| data.covers(path))
            .cloned()
            .collect();
        let base = changes::base(ctx.run_dir)?;
        crate::test_targets::for_changed_tests_with_data_at(
            ctx.top,
            &selected,
            &tests,
            &data_files,
            &base,
        )
    };
    add_upfront_no_fail_fast(ctx, at, &mut selected)?;
    Ok(Some(selected))
}

/// Add `--no-fail-fast` to a configured whole-suite `cargo test` command on its first run.
fn add_upfront_no_fail_fast(
    ctx: &Ctx,
    at: config::At<'_>,
    selected: &mut config::SelectedTest,
) -> Result<(), PackError> {
    if !selected.skipped
        && selected.paths.is_none()
        && config::test_command(ctx.top, at)?.as_deref() == Some(selected.command.as_str())
        && let Some(command) = crate::base_failures::upfront_no_fail_fast(&selected.command)
    {
        selected.command = command;
    }
    Ok(())
}

/// Sets the tree label of this request's command entries from the current run tree.
pub(crate) fn trace_tree(ctx: &Ctx) {
    if let Some(tree) = crate::static_overlap::tree_label(ctx.top, ctx.run_dir) {
        crate::trace::tree(tree);
    }
}

/// Sets the tree label from a change snapshot that the caller already read.
fn trace_tree_of(ctx: &Ctx, snapshot: &serde_json::Value) {
    if let Some(tree) = crate::static_overlap::tree_label_of(ctx.top, ctx.run_dir, snapshot) {
        crate::trace::tree(tree);
    }
}

pub fn test_first(ctx: &Ctx) -> Verdict {
    verdict(test_first_check(ctx, None, None).map(|_| ()))
}
/// `test-first` after a build that changed no production code (contract §6, "`test-first` after
/// `build`"). No failing test is needed, so no test command runs here. The ticket must still
/// match its seal, and ADLC locks it as any passed `test-first` does.
pub fn test_first_without_proof(ctx: &Ctx) -> Verdict {
    verdict((|| {
        crate::static_overlap::clear_reused(ctx.run_dir)?;
        crate::test_overlap::clear_reused(ctx.run_dir)?;
        test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
        test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)
    })())
}
pub fn test_first_on_base(
    ctx: &Ctx,
    base: &str,
    boundary: &str,
    boundary_advanced: bool,
) -> Result<Option<crate::base_proof::Proof>, PackError> {
    test_first_check(ctx, Some((base, boundary_advanced)), Some(boundary))
}
fn test_first_check(
    ctx: &Ctx,
    base: Option<(&str, bool)>,
    boundary: Option<&str>,
) -> Result<Option<crate::base_proof::Proof>, PackError> {
    trace_tree(ctx);
    clear_selected_scope(ctx.run_dir);
    clear_related_tests(ctx.run_dir);
    crate::static_overlap::clear_reused(ctx.run_dir)?;
    crate::test_overlap::clear_reused(ctx.run_dir)?;
    test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    // Only the test command of this check names the tests that failed before the change.
    crate::test_failure::clear_before(ctx.run_dir)?;
    let ticket = ticket::load(&change_dir(ctx).join("ticket.json"), ctx.run).map_err(problems)?;
    config::static_checks(ctx.top, config::At::Run(ctx.run_dir), manifest::builtin()?)?;
    let files = changed(ctx)?;
    // Implementation files are writable here only for their inline test modules. After
    // `minimal` or `build`, the recorded commit is the base, so its code changes do not count.
    // The proof still runs against the run's starting tree.
    let module_tests = module_tests(
        ctx,
        "test-first",
        boundary.or(base.map(|(base, _)| base)),
        &files,
    )?;
    let data = test_data_at_run_base(ctx)?;
    let packs = data.with_tests(manifest::builtin()?);
    let packs = packs.as_ref();
    refuse_unsafe_test_data(packs, &data, &files, true)?;
    if !ctx.tests_required && ticket["tests"]["required"] == false {
        without_tests(ctx, &ticket)?;
        return Ok(None);
    }
    // Test data from the base config's `test.dataFiles` counts as a test.
    let mut tests: Vec<_> = files
        .iter()
        .filter(|path| {
            ctx.top.join(path).is_file() && crate::test_data::is_test_or_data(packs, &data, path)
        })
        .cloned()
        .collect();
    tests.extend(module_tests);
    tests.sort();
    if tests.is_empty() {
        return Err(PackError::new(
            "No test file changed since the run started.",
            "Write a test under a built-in pack's testFiles globs, then call done.",
        )
        .with_cause("no-test-file"));
    }
    let selected = selected_test(ctx.top, ctx.run_dir, &files)?;
    // A command that edits the tests it runs cannot prove them.
    let frozen = test_record::freeze(ctx.top, &tests)?;
    // Run test-file format and static checks before executing the test command so
    // formatting, lint, and type errors fail fast instead of after a slow test run.
    let mut reused = Vec::new();
    let mut reused_tests = Vec::new();
    test_file_checks(ctx, packs, &tests, &frozen, true, &mut reused)?;
    // At HEAD only the new tests need to fail, so Cargo runs just their targets.
    // A changed test data file has no Cargo target of its own: try narrowing to the
    // changed pack/module tests first, and fall back to the configured command only if
    // the narrowed run passes.
    let code_tests: Vec<String> = tests
        .iter()
        .filter(|path| packs.iter().any(|pack| pack.is_test(path)) || !data.covers(path))
        .cloned()
        .collect();
    let has_data_only = code_tests.len() < tests.len();
    let run_base = changes::base(ctx.run_dir)?;
    let at_head =
        crate::test_targets::for_changed_tests_at(ctx.top, &selected, &code_tests, &run_base);
    let proof = match base {
        Some((base, advanced)) => match crate::base_proof::test_first(ctx, base, &tests, &selected)
        {
            // A later escalation can still have work left for build. If Run A
            // fails, the ordinary failure at HEAD can prove that work.
            Err(mut error)
                if advanced
                    && matches!(
                        error.cause,
                        Some("base-proof-base-red" | "base-proof-no-test-ran")
                    ) =>
            {
                match test_first_at_head_with_data_fallback(
                    ctx,
                    &at_head,
                    &selected,
                    &tests,
                    has_data_only,
                    &mut reused_tests,
                ) {
                    Ok(()) => Ok(None),
                    Err(at_head) if at_head.cause == Some("test-passed") => {
                        error.next = if error.cause == Some("base-proof-base-red") {
                            "If work remains for build, commit a test for it that fails at HEAD, then call done. Otherwise, rebase onto a green base and start a new run, or ask the owner to stop this run with the `confirm` action, kind `stop`.".into()
                        } else {
                            format!(
                                "If work remains for build, commit a test for it that fails at HEAD, then call done. Otherwise: {}",
                                error.next
                            )
                        };
                        Err(error)
                    }
                    Err(at_head) => Err(at_head),
                }
            }
            result => result.map(Some),
        },
        None => test_first_at_head_with_data_fallback(
            ctx,
            &at_head,
            &selected,
            &tests,
            has_data_only,
            &mut reused_tests,
        )
        .map(|()| None),
    };
    frozen.unchanged(ctx.top, "the test command")?;
    let proof = proof?;
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    save_reused_evidence(ctx, "test-first", &reused)?;
    save_reused_test_evidence(ctx, "test-first", &reused_tests)?;
    Ok(proof)
}

fn test_first_at_head_with_data_fallback(
    ctx: &Ctx,
    at_head: &config::SelectedTest,
    selected: &config::SelectedTest,
    tests: &[String],
    has_data_only: bool,
    reused_tests: &mut Vec<crate::test_overlap::ReusedResult>,
) -> Result<(), PackError> {
    match test_first_at_head(ctx, at_head, selected, tests, has_data_only, reused_tests) {
        Err(error)
            if error.cause == Some("test-passed")
                && has_data_only
                && at_head.commands() != selected.commands() =>
        {
            test_first_at_head(ctx, selected, selected, tests, has_data_only, reused_tests)
        }
        other => other,
    }
}

/// The route for a file that a test needs and that `test-first` may not write (contract §4,
/// "New test files"). The `test-first` refusals for such a file end with it.
pub const WAITS_FOR_BUILD: &str = "A schema, a protected file or other code that a test needs changes at build. Let the test fail on it until then.";

/// The test data of the run base's config (contract §6, "Test data files").
pub(crate) fn test_data_at_run_base(ctx: &Ctx) -> Result<crate::test_data::TestData, PackError> {
    crate::test_data::TestData::at_base(ctx.top, &changes::base(ctx.run_dir)?)
}

/// Refuses a changed path that a `test.dataFiles` glob matches but that cannot be test
/// data, such as a trust root. A pack test file is a test, so it passes. At `test-first`
/// the next action also names the route for such a file: [`WAITS_FOR_BUILD`].
pub fn refuse_unsafe_test_data(
    packs: &[manifest::Pack],
    data: &crate::test_data::TestData,
    files: &[String],
    test_first: bool,
) -> Result<(), PackError> {
    let refused: Vec<String> = data
        .refused(
            files
                .iter()
                .map(String::as_str)
                .filter(|path| !packs.iter().any(|pack| pack.is_test(path))),
        )
        .into_iter()
        .map(|(path, reason)| format!("`{path}` ({reason})"))
        .collect();
    if refused.is_empty() {
        return Ok(());
    }
    Err(PackError::new(
        format!(
            "{} matched by test.dataFiles cannot be test data: {}.",
            if refused.len() == 1 { "A changed file" } else { "Changed files" },
            refused.join(", ")
        ),
        format!(
            "Restore those files (see git diff) and put the data in a plain data file under a test.dataFiles glob, then call done.{}",
            if test_first { format!(" {WAITS_FOR_BUILD}") } else { String::new() }
        ),
    )
    .with_cause("code-changed"))
}

/// The changed files whose inline test modules changed, and nothing else (contract 11.1).
///
/// ADLC compares each file that has a test module at `base` (the run base by default) or on
/// disk. It refuses a change outside the modules, and a file that it cannot parse, because then it
/// cannot find the module. `step` is `test-first` or `base-proof`, the steps that write only tests.
pub(crate) fn module_tests(
    ctx: &Ctx,
    step: &str,
    base: Option<&str>,
    files: &[String],
) -> Result<Vec<String>, PackError> {
    // Code that a test needs comes at build: test-first lets the test fail on it until then,
    // and a retroactive run's commits already hold their code.
    let after_restore = if step == "test-first" {
        format!(" {WAITS_FOR_BUILD}")
    } else {
        String::new()
    };
    let candidates: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|path| crate::test_modules::rule_for(path).is_some())
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let base = match base {
        Some(base) => base.to_owned(),
        None => changes::base(ctx.run_dir)?,
    };
    let base = changes::BaseFiles::read(ctx.top, &base, &candidates)?;
    let mut tests = Vec::new();
    let mut code = Vec::new();
    let mut unparsed = Vec::new();
    for path in candidates {
        let before = base.bytes(path)?;
        let after = match std::fs::symlink_metadata(ctx.top.join(path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            _ => Some(std::fs::read(ctx.top.join(path)).map_err(|e| {
                PackError::new(
                    format!("Cannot read `{path}`: {e}."),
                    format!("Make `{path}` readable, then call done again."),
                )
            })?),
        };
        match crate::test_modules::change(path, before.as_deref(), after.as_deref()) {
            Some(crate::test_modules::Change::Tests) if after.is_some() => {
                tests.push(path.to_owned());
            }
            Some(crate::test_modules::Change::Code) => code.push(format!("`{path}`")),
            Some(crate::test_modules::Change::Unparsed(reason)) => {
                unparsed.push(format!("`{path}` ({reason})"));
            }
            _ => {}
        }
    }
    if !unparsed.is_empty() {
        return Err(PackError::new(
            format!(
                "ADLC cannot parse {}, so it cannot find the #[cfg(test)] module. It treats the whole file as code, and {step} may not change code.",
                unparsed.join(", ")
            ),
            "Fix the syntax error, or restore the file and put the test in a file that matches testFiles, then call done.",
        )
        .with_cause("code-changed"));
    }
    if !code.is_empty() {
        return Err(PackError::new(
            format!(
                "{step} changed code outside the #[cfg(test)] modules of {}.",
                code.join(", ")
            ),
            format!(
                "Restore the code outside the test modules (see git diff) and change only tests, then call done.{after_restore}"
            ),
        )
        .with_cause("code-changed"));
    }
    Ok(tests)
}

/// The selected commands count as one: the first command that fails is the proof.
/// `configured` holds the commands before Cargo was limited to the changed tests: the
/// failed tests are read with them. `has_data` is true when a test of `test-first` is a
/// test data file, which no test name can match.
fn test_first_at_head(
    ctx: &Ctx,
    selected: &config::SelectedTest,
    configured: &config::SelectedTest,
    tests: &[String],
    has_data: bool,
    reused_tests: &mut Vec<crate::test_overlap::ReusedResult>,
) -> Result<(), PackError> {
    let run = setup::RunTests::read(ctx.top, tests);
    removing_check_outputs(ctx, || {
        run_test_first_at_head(
            ctx,
            selected,
            configured,
            &run,
            tests,
            has_data,
            reused_tests,
        )
    })
}

fn run_test_first_at_head(
    ctx: &Ctx,
    selected: &config::SelectedTest,
    configured: &config::SelectedTest,
    run: &setup::RunTests,
    tests: &[String],
    has_data: bool,
    reused_tests: &mut Vec<crate::test_overlap::ReusedResult>,
) -> Result<(), PackError> {
    let configured = configured.commands();
    let commands: Vec<String> = selected.commands().into_iter().map(str::to_owned).collect();
    let settled = crate::test_overlap::settle(ctx, "test-first", &commands);
    for (index, command) in selected.commands().into_iter().enumerate() {
        // A passing result of the same command on this code, such as from `build`, makes
        // the command pass at HEAD without a run.
        if let Some(entry) = settled.reused(command) {
            reused_tests.push(entry.clone());
            continue;
        }
        let id = command_id("test", index);
        let remaining = ctx
            .deadline
            .saturating_duration_since(adlc_base::clock::now());
        if let Some(error) =
            crate::test_command_guard::before_command(ctx, &settled, command, remaining)
        {
            return Err(error);
        }
        let limits = limits(ctx, "test-first", &id)?;
        let before = changes::snapshot(ctx.top, ctx.run_dir).ok();
        let ran = run_scoped_test(ctx, command, &limits)
            .map_err(|error| setup::program(error, None, "Test command", false))?;
        setup::failed_output(ctx.top, &ran, &limits, "Test command", false)?;
        setup::fixture_not_run(&ran, &limits, &format!("The test command `{command}`"))?;
        setup::tests_timed_out(
            &ran,
            &limits,
            &format!("The test command `{command}`"),
            Some(run),
        )?;
        match ran.exit {
            Exit::Code(0) => {
                if let Some(before) = before.as_ref() {
                    crate::test_overlap::record(
                        ctx,
                        "test-first",
                        command,
                        &id,
                        u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                        before,
                    );
                }
            }
            Exit::Code(_) => {
                let log = limits
                    .log
                    .as_deref()
                    .and_then(|log| std::fs::read(log).ok())
                    .filter(|bytes| bytes.len() < command::LOG_BYTES);
                let whole = log.is_some();
                let output = log.map_or_else(
                    || ran.tail.clone(),
                    |bytes| String::from_utf8_lossy(&bytes).into_owned(),
                );
                let read_as = configured.get(index).copied().unwrap_or(command);
                if let Exit::Code(code) = ran.exit
                    && let Some(error) = pytest_refusal(ctx, read_as, command, &output, code, tests)
                {
                    return Err(error);
                }
                if !has_data
                    && let Some(error) =
                        outside_run(ctx.top, run, tests, &output, whole, command, read_as)
                {
                    return Err(error);
                }
                // The limit to the changed tests adds target and filter words that the
                // reader of failed tests does not take; the output has the same shape.
                crate::test_failure::save_before(
                    ctx.run_dir,
                    &failed_before_change(ctx.top, read_as, &output, tests),
                )?;
                return Ok(());
            }
            // The agent cannot change the configured command or its time limit, so a stop
            // at that limit goes to the owner at once (contract §6, "`test-first`: what
            // passes through and what refuses").
            Exit::TimedOut => {
                crate::test_overlap::record_timeout(
                    ctx,
                    "test-first",
                    command,
                    &id,
                    u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                    step_budget(ctx.top, ctx.run_dir),
                    limits.timeout,
                );
                let mut facts = vec![format!(
                    "The test command `{command}` ran for {} s, and ADLC stopped it at the step time limit.",
                    ran.took.as_secs()
                )];
                let program = command.split_whitespace().next().unwrap_or_default();
                if Path::new(program)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    == Some("cargo")
                {
                    let output = output_of(ctx, "test-first", &id, &ran);
                    facts.push(crate::test_targets::CargoProgress::of(&output).text());
                }
                facts.push(TEST_FIRST_TIMED_OUT_TEXT.into());
                return Err(PackError::new(facts.join("\n"), TEST_FIRST_TIMED_OUT_NEXT)
                    .with_cause(TIMED_OUT_CAUSE));
            }
            Exit::Signal => {
                return Err(PackError::new(
                    format!(
                        "A signal stopped the test command `{command}` before it ended. Thus its failure proves nothing.\n{}",
                        ran.tail
                    ),
                    "Find what stopped the test command, for example a crash of a test program or too little memory. Then call done.",
                )
                .with_cause("test-failed"));
            }
        }
    }
    Err(PackError::new(
        format!(
            "The test command `{}` passed; it must fail first.",
            selected.label()
        ),
        "Change the test so it fails for the missing behaviour, then call done.",
    )
    .with_cause("test-passed"))
}

/// The refusal for the failed `test-first` output of a pytest command, or `None` when the
/// output is proof or the command has no runner form that reads the pytest summary
/// (contract §6, "`test-first`: pytest outcomes"). `read_as` is the configured command.
fn pytest_refusal(
    ctx: &Ctx,
    read_as: &str,
    command: &str,
    output: &str,
    code: i32,
    tests: &[String],
) -> Option<PackError> {
    let base = changes::base(ctx.run_dir).ok()?;
    let packs = manifest::builtin().ok()?;
    let summary = crate::test_runner::failure_summary(ctx.top, &base, packs, read_as)?;
    (summary == crate::pytest_outcome::PYTEST).then(|| {
        crate::pytest_outcome::refusal(
            output,
            code,
            &format!("The test command `{command}`"),
            tests,
        )
    })?
}

/// The refusal when the failed `test-first` output of `command` names failed tests and none
/// of them is a run test (contract §6, "`test-first`: only a run test is proof"). A run
/// test is named by a function of the run's test files, or is in one of its standalone
/// test modules. A changed Rust file under a `tests/` folder that is neither a target nor
/// a standalone test module can hold any test, so then every failure is proof.
///
/// `whole` is true when `output` is the whole log. A cut tail can leave out the line of a
/// failed run test, so it refuses only when its `failures:` lists are complete. When the
/// output names the target of each failed test, read as `read_as`, a module test must be
/// in the module's target too: a source module of the same name is not the module.
fn outside_run(
    top: &Path,
    run: &setup::RunTests,
    tests: &[String],
    output: &str,
    whole: bool,
    command: &str,
    read_as: &str,
) -> Option<PackError> {
    let nextest = crate::nextest::is_nextest_run(read_as);
    let names = if nextest {
        crate::failed_tests::names_of(read_as, output)
    } else {
        setup::failed_test_names(output)
    };
    if !whole {
        let complete = if nextest {
            crate::nextest::parse_output(output).is_some_and(|report| report.complete)
        } else {
            complete_named_failures(output, names.len())
        };
        if !complete {
            return None;
        }
    }
    let mut modules = Vec::new();
    for path in tests.iter().filter(|path| unowned_test_file(path)) {
        modules.push(standalone_test_module(top, path)?);
    }
    let found = crate::test_targets::cargo_failed_tests(read_as, output);
    setup::outside_run_names(
        names,
        &format!("The test command `{command}`"),
        run,
        |name| {
            modules.iter().any(|module| {
                if !name.starts_with(&format!("{}::", module.module)) {
                    return false;
                }
                let Some(found) = &found else {
                    return true;
                };
                let named: Vec<_> = found
                    .tests
                    .iter()
                    .filter(|test| test.name == name)
                    .collect();
                named.is_empty() || named.iter().any(|test| module.contains(test))
            })
        },
    )
}

/// The failed tests in the `test-first` output of `command` that are not tests of
/// `test-first` (contract §6, "Tests that failed before the change"). A test counts as one
/// of the run's tests as at `build`: an integration test by its target or its standalone
/// test module, a unit test by a function of its name in a test of `test-first`. When such
/// a test is a Rust file under a `tests/` folder that is no target of its own and no
/// standalone test module, any target can use it, so none counts. A standalone test module
/// needs a complete list of failed tests.
fn failed_before_change(
    top: &Path,
    command: &str,
    output: &str,
    tests: &[String],
) -> crate::test_failure::BeforeChange {
    let mut before = crate::test_failure::BeforeChange::default();
    let Some(found) = crate::test_targets::cargo_failed_tests(command, output) else {
        return before;
    };
    let mut modules = Vec::new();
    for path in tests.iter().filter(|path| unowned_test_file(path)) {
        match standalone_test_module(top, path) {
            Some(module) => modules.push(module),
            None => return before,
        }
    }
    if !modules.is_empty() {
        let complete = if crate::nextest::is_nextest_run(command) {
            crate::nextest::is_complete(output, &found)
        } else {
            complete_named_failures(output, found.tests.len())
        };
        if !complete {
            return before;
        }
    }
    let targets: BTreeSet<String> = tests
        .iter()
        .filter_map(|path| crate::test_targets::cargo_target_of(path))
        .collect();
    for test in &found.tests {
        let own = match test.integration_target() {
            Some(target) => {
                targets.contains(target) || modules.iter().any(|module| module.contains(test))
            }
            None => defines_function(
                top,
                tests,
                test.name.rsplit("::").next().unwrap_or(&test.name),
            ),
        };
        if !own {
            before.add(test);
        }
    }
    before
}

/// The log id of a selected command: `id` for the first, `{id}-{n}` after.
pub(crate) fn command_id(id: &str, index: usize) -> String {
    if index == 0 {
        id.into()
    } else {
        format!("{id}-{}", index + 1)
    }
}

pub(crate) fn test_file_checks(
    ctx: &Ctx,
    packs: &[manifest::Pack],
    tests: &[String],
    frozen: &test_record::Frozen,
    config_open: bool,
    reused: &mut Vec<crate::static_overlap::ReusedPass>,
) -> Result<(), PackError> {
    let overrides = config::static_checks(ctx.top, config::At::Run(ctx.run_dir), packs)?;
    let repository_checks = config::repository_checks(ctx.top, config::At::Run(ctx.run_dir))?;
    config::validate_repository_covers(&repository_checks, packs)?;
    let base = changes::base(ctx.run_dir)?;
    let snapshot = changes::snapshot(ctx.top, ctx.run_dir)?;
    let resolver = Resolver::new(ctx.top, &base, &overrides);
    let choice = crate::rule_packs::at_base(ctx.top, &base)?;
    let files_by_pack = packs
        .iter()
        .map(|pack| {
            let files = tests
                .iter()
                .filter(|file| {
                    ctx.top.join(file).is_file()
                        && (pack.is_test(file) || pack.has_test_modules(file))
                })
                .cloned()
                .collect::<Vec<_>>();
            (pack, files)
        })
        .filter(|(_, files)| !files.is_empty())
        .collect::<Vec<_>>();
    // The checks that would run at test-first, before covers skips any of them.
    let mut cover_checks = Vec::new();
    let mut pack_test_first: BTreeMap<String, (Vec<String>, CoverPolicy)> = BTreeMap::new();
    for (pack, files) in &files_by_pack {
        for check in &pack.static_checks {
            if !(check.format || check.test_first.is_some()) {
                continue;
            }
            let key = format!("{}/{}", pack.id, check.id);
            let resolved = resolver.resolve(&key, check);
            if resolved.source == Source::Unconfigured {
                continue;
            }
            let scoped = (resolved.source == Source::Pack)
                .then(|| nearest_command(ctx.top, check, files))
                .flatten();
            let command = scoped.as_deref().unwrap_or(resolved.command.as_ref());
            let policy = (!check.format)
                .then(|| check.test_first.as_ref().expect("test-first check"))
                .map(|policy| CoverPolicy {
                    allow: policy.allow.clone(),
                    refuse: policy.refuse.clone(),
                });
            if !check.format
                && check.lint.is_none()
                && let Some(policy) = &policy
            {
                pack_test_first.insert(key.clone(), (files.clone(), policy.clone()));
            }
            cover_checks.push(CoverCheck {
                key,
                covers: check.covers.clone(),
                files: files.clone(),
                uses_files: uses_files(command),
                policy,
            });
        }
    }
    let mut repository_lint_keys = BTreeSet::new();
    for repository in &repository_checks {
        let Some(kind) = repository.kind else {
            continue;
        };
        let files: Vec<String> = repository
            .matching(tests)
            .into_iter()
            .filter(|path| ctx.top.join(path).is_file())
            .cloned()
            .collect();
        if files.is_empty() {
            continue;
        }
        let key = repository.key();
        if kind == config::RepositoryCheckKind::Lint {
            repository_lint_keys.insert(key.clone());
        }
        cover_checks.push(CoverCheck {
            key,
            covers: repository.covers.clone(),
            files,
            uses_files: uses_files(&repository.command),
            policy: (kind == config::RepositoryCheckKind::Lint).then(CoverPolicy::default),
        });
    }
    let edges = cover_edges(&cover_checks);
    let skipped = skipped_keys(&cover_checks, &edges);
    let mut covered_pack_checks: BTreeMap<String, Vec<(Vec<String>, CoverPolicy)>> =
        BTreeMap::new();
    for (index, check) in cover_checks.iter().enumerate() {
        if repository_lint_keys.contains(&check.key) {
            covered_pack_checks.insert(
                check.key.clone(),
                transitive_covered(&edges, index)
                    .into_iter()
                    .filter_map(|covered| pack_test_first.get(&cover_checks[covered].key))
                    .cloned()
                    .collect(),
            );
        }
    }
    // Run format checks first, then in-process adlc-lint checks (milliseconds), then
    // external static checks (such as linters or type checkers).
    for (format, in_process_lint) in [(true, false), (false, true), (false, false)] {
        for (pack, files) in &files_by_pack {
            for check in pack
                .static_checks
                .iter()
                .filter(|check| check.format == format && (format || check.test_first.is_some()))
            {
                let key = format!("{}/{}", pack.id, check.id);
                if skipped.contains(&key) {
                    continue;
                }
                let id = format!("{}-{}", pack.id, check.id);
                let resolved = resolver.resolve(&key, check);
                if resolved.source == Source::Unconfigured {
                    continue;
                }
                let is_in_process_lint =
                    !format && check.lint.is_some() && resolved.source == Source::Pack;
                if is_in_process_lint != in_process_lint {
                    continue;
                }
                let scoped = (resolved.source == Source::Pack)
                    .then(|| nearest_command(ctx.top, check, files))
                    .flatten();
                let command = scoped.as_deref().unwrap_or(resolved.command.as_ref());
                if check.lint.is_none() || resolved.source != Source::Pack {
                    // The pack's own command runs a tool that `setup.bins` finds under another
                    // file name.
                    let runs = if scoped.is_none() && resolved.source == Source::Pack {
                        crate::setup::resolved(ctx.top, pack, command)
                    } else {
                        command.to_owned()
                    };
                    let cache_files = command_files(&runs, files);
                    if let Some(pass) = crate::static_overlap::lookup(
                        ctx.top,
                        ctx.run_dir,
                        &base,
                        &snapshot,
                        &key,
                        &runs,
                        &cache_files,
                    ) {
                        reused.push(crate::static_overlap::ReusedPass::of(&pass));
                    } else {
                        let (ran, limit) = guard_test_file_check(ctx, frozen, format, || {
                            let mut limit = limits(ctx, "test-first", &id)?;
                            if !format {
                                limit.kind = Kind::Static;
                            }
                            let ran = crate::trace::without_causes(|| {
                                command::run_args(ctx.top, &runs, files, &limit)
                            });
                            Ok((ran, limit))
                        })?;
                        let passed = ran
                            .as_ref()
                            .ok()
                            .filter(|ran| ran.passed())
                            .map(|ran| u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX));
                        let checked = Checked {
                            check,
                            key: &key,
                            command,
                            source: resolved.source,
                            config_open,
                        };
                        check_test_file_output(ctx, &checked, files, &limit, ran)?;
                        if let Some(ms) = passed {
                            crate::static_overlap::record(
                                ctx.top,
                                ctx.run_dir,
                                &base,
                                &snapshot,
                                "test-first",
                                &crate::static_overlap::PassInput {
                                    check: key.clone(),
                                    id: id.clone(),
                                    command: runs,
                                    files: cache_files,
                                    ms,
                                },
                            );
                        }
                    }
                }
                if let Some(file) = &check.lint {
                    let report = guard_test_file_check(ctx, frozen, format, || {
                        limits(ctx, "test-first", &id)?;
                        let mut changed = changes::ChangeSnapshot::read_in(
                            ctx.top,
                            ctx.run_dir,
                            &changes::base(ctx.run_dir)?,
                        )?;
                        let docs = test_lint_docs(pack, file, resolved.source, &choice)?;
                        crate::lint::run_files(ctx.top, &mut changed, docs, files, None)
                    })?;
                    test_file_check_budget(ctx.deadline, &key, None)?;
                    if let Some(message) = crate::lint::failure(&report) {
                        return Err(static_test_error(&key, command, &message));
                    }
                }
            }
        }
        if format {
            repository_test_file_checks(
                ctx,
                tests,
                frozen,
                config::RepositoryCheckKind::Format,
                &repository_checks,
                &skipped,
                &covered_pack_checks,
                &base,
                &snapshot,
                reused,
            )?;
        }
    }
    repository_test_file_checks(
        ctx,
        tests,
        frozen,
        config::RepositoryCheckKind::Lint,
        &repository_checks,
        &skipped,
        &covered_pack_checks,
        &base,
        &snapshot,
        reused,
    )
}

/// Runs each repository check of `kind` on the test files that it matches, from the run's
/// config (contract §11.1, "Repository checks"). A format check refuses the test files that
/// its output names as unformatted. A lint check refuses them as a pack check with
/// `testFirst: {}` does, or judges them as each covered pack check it stands in for.
#[allow(clippy::too_many_arguments)]
fn repository_test_file_checks(
    ctx: &Ctx,
    tests: &[String],
    frozen: &test_record::Frozen,
    kind: config::RepositoryCheckKind,
    repository_checks: &[config::RepositoryCheck],
    skipped: &BTreeSet<String>,
    covered_pack_checks: &BTreeMap<String, Vec<(Vec<String>, CoverPolicy)>>,
    base: &str,
    snapshot: &serde_json::Value,
    reused: &mut Vec<crate::static_overlap::ReusedPass>,
) -> Result<(), PackError> {
    let format = kind == config::RepositoryCheckKind::Format;
    for repository in repository_checks {
        if repository.kind != Some(kind) {
            continue;
        }
        let files: Vec<String> = repository
            .matching(tests)
            .into_iter()
            .filter(|path| ctx.top.join(path).is_file())
            .cloned()
            .collect();
        if files.is_empty() {
            continue;
        }
        let key = repository.key();
        if skipped.contains(&key) {
            continue;
        }
        let id = key.replace('/', "-");
        let cache_files = command_files(&repository.command, &files);
        if let Some(pass) = crate::static_overlap::lookup(
            ctx.top,
            ctx.run_dir,
            base,
            snapshot,
            &key,
            &repository.command,
            &cache_files,
        ) {
            reused.push(crate::static_overlap::ReusedPass::of(&pass));
            continue;
        }
        let (ran, limit) = guard_test_file_check(ctx, frozen, format, || {
            let mut limit = limits(ctx, "test-first", &id)?;
            if !format {
                limit.kind = Kind::Static;
            }
            let ran = crate::trace::without_causes(|| {
                command::run_args(ctx.top, &repository.command, &files, &limit)
            });
            Ok((ran, limit))
        })?;
        let passed = ran
            .as_ref()
            .ok()
            .filter(|ran| ran.passed())
            .map(|ran| u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX));
        let Some((ran, output)) = failed_check_output(ctx, &key, format, &limit, ran)? else {
            if let Some(ms) = passed {
                crate::static_overlap::record(
                    ctx.top,
                    ctx.run_dir,
                    base,
                    snapshot,
                    "test-first",
                    &crate::static_overlap::PassInput {
                        check: key.clone(),
                        id: id.clone(),
                        command: repository.command.clone(),
                        files: cache_files,
                        ms,
                    },
                );
            }
            continue;
        };
        if format {
            format_refusal(ctx, &key, &repository.command, &files, &ran, &output)?;
        } else {
            let lines = match covered_pack_checks
                .get(&key)
                .filter(|covered| !covered.is_empty())
            {
                None => static_output_failures(&output, ctx.top, &files, &[], &[]),
                Some(covered) => {
                    let mut lines = Vec::new();
                    let mut covered_files = BTreeSet::new();
                    for (pack_files, policy) in covered {
                        covered_files.extend(pack_files.iter().cloned());
                        for line in static_output_failures(
                            &output,
                            ctx.top,
                            pack_files,
                            &policy.allow,
                            &policy.refuse,
                        ) {
                            if !lines.contains(&line) {
                                lines.push(line);
                            }
                        }
                    }
                    let own: Vec<String> = files
                        .iter()
                        .filter(|file| !covered_files.contains(*file))
                        .cloned()
                        .collect();
                    if !own.is_empty() {
                        for line in static_output_failures(&output, ctx.top, &own, &[], &[]) {
                            if !lines.contains(&line) {
                                lines.push(line);
                            }
                        }
                    }
                    lines
                }
            };
            if !lines.is_empty() {
                return Err(static_test_error(
                    &key,
                    &repository.command,
                    &lines.join("\n"),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn test_lint_docs(
    pack: &manifest::Pack,
    file: &str,
    source: Source<'_>,
    choice: &crate::rule_packs::Choice,
) -> Result<Vec<adlc_lint::Doc>, PackError> {
    if source == Source::Pack {
        Ok(crate::lint::document(pack, file, choice)?
            .into_iter()
            .collect())
    } else {
        Ok(Vec::new())
    }
}

fn guard_test_file_check<T>(
    ctx: &Ctx,
    frozen: &test_record::Frozen,
    format: bool,
    run: impl FnOnce() -> Result<T, PackError>,
) -> Result<T, PackError> {
    let label = if format {
        "format check"
    } else {
        "static check"
    };
    let before = changes::snapshot(ctx.top, ctx.run_dir)?;
    let result = run();
    let paths = changes::differ(&before, &changes::snapshot(ctx.top, ctx.run_dir)?);
    let paths = without_check_outputs(ctx.top, ctx.run_dir, &before, paths)?;
    if !paths.is_empty() {
        return Err(code_changed(&format!("A {label}"), &paths));
    }
    if !test_record::drift(ctx.top, frozen).is_empty() {
        return Err(PackError::new(
            format!("Test files or config changed while a {label} ran."),
            "Restore the tests and config, remove the self-editing behaviour, then call done again.",
        ).with_cause("tests-changed"));
    }
    result
}

/// One test-first check and where its command comes from.
struct Checked<'a> {
    check: &'a manifest::StaticCheck,
    key: &'a str,
    command: &'a str,
    source: Source<'a>,
    /// Whether `.adlc/config.json` can still change, so a broken command can be fixed in this run.
    config_open: bool,
}

fn check_test_file_output(
    ctx: &Ctx,
    checked: &Checked<'_>,
    files: &[String],
    limit: &Limits,
    ran: Result<command::Ran, PackError>,
) -> Result<(), PackError> {
    let Checked {
        check,
        key,
        command,
        ..
    } = *checked;
    let Some((ran, output)) = failed_check_output(ctx, key, check.format, limit, ran)? else {
        return Ok(());
    };
    if !check.format {
        let policy = check
            .test_first
            .as_ref()
            .expect("check opted in to test-first");
        let lines = static_output_failures(&output, ctx.top, files, &policy.allow, &policy.refuse);
        if !lines.is_empty() {
            return Err(static_test_error(key, command, &lines.join("\n")));
        }
        // A pack default that fails this way lacks its tools; static-checks reads that as setup.
        if checked.config_open
            && checked.source != Source::Pack
            && check.lint.is_none()
            && !has_located_diagnostic(&output)
        {
            return Err(unlocated_static_error(checked, ran.exit, &ran.tail));
        }
        return Ok(());
    }
    format_refusal(ctx, key, command, files, &ran, &output)
}

/// The run and output of a test-first check that failed. `None` when it passed, or when its
/// program is missing: `static-checks` reports that.
fn failed_check_output(
    ctx: &Ctx,
    key: &str,
    format: bool,
    limit: &Limits,
    ran: Result<command::Ran, PackError>,
) -> Result<Option<(command::Ran, String)>, PackError> {
    let ran = match ran {
        Ok(ran) => Some(ran),
        Err(error) if error.kind == crate::ErrorKind::ProgramUnavailable => None,
        Err(error) => return Err(error),
    };
    test_file_check_budget(ctx.deadline, key, ran.as_ref())?;
    let Some(ran) = ran.filter(|ran| !ran.passed()) else {
        return Ok(None);
    };
    let log = limit.log.as_ref().expect("step limits always set a log");
    let label = if format {
        "format check"
    } else {
        "static check"
    };
    let output = std::fs::read(log).map_err(|e| {
        PackError::new(
            format!("Cannot read {label} output `{}`: {e}.", log.display()),
            "Make the command log readable, then call done again.",
        )
    })?;
    Ok(Some((ran, String::from_utf8_lossy(&output).into_owned())))
}

/// Refuses the test files that the output of a failed format check names.
fn format_refusal(
    ctx: &Ctx,
    key: &str,
    command: &str,
    files: &[String],
    ran: &command::Ran,
    output: &str,
) -> Result<(), PackError> {
    let unformatted: Vec<_> = files
        .iter()
        .filter(|file| format_output_names(output, file, &ctx.top.join(file).to_string_lossy()))
        .map(|file| format!("`{file}`"))
        .collect();
    if unformatted.is_empty() {
        return Ok(());
    }
    let exit = exit_text(ran.exit);
    Err(PackError::new(
        format!(
            "Static check `{key}` (`{command}`) failed with {exit}.\nUnformatted test files: {}.\n{}",
            unformatted.join(", "),
            ran.tail
        ),
        format!(
            "Format the test files named above so `{command}` passes, then commit only the test-file changes and call done."
        ),
    ).with_cause("format-failed"))
}

/// The text for an exit status, as refusals print it.
pub fn exit_text(exit: Exit) -> String {
    match exit {
        Exit::Code(code) => format!("exit code {code}"),
        Exit::Signal => "a signal".into(),
        Exit::TimedOut => "a timeout".into(),
    }
}

/// Where to fix the command of static check `key`, by the source of its command.
pub fn static_command_fix(key: &str, source: Source<'_>) -> String {
    let entry = format!("the `.adlc/config.json` `staticChecks` entry `{key}`");
    match source {
        Source::Config => format!("Fix {entry}"),
        Source::Script(name) => {
            format!("Fix the `package.json` script `{name}`, or set {entry}")
        }
        Source::Pack => format!("Install the pack's tools, or set {entry}"),
        Source::Unconfigured => format!("Configure the check's tool, or set {entry}"),
    }
}

fn unlocated_static_error(checked: &Checked<'_>, exit: Exit, tail: &str) -> PackError {
    let Checked {
        key,
        command,
        source,
        ..
    } = *checked;
    let tail = head_and_tail(tail);
    PackError::new(
        format!(
            "Static check `{key}` (`{command}`) failed with {} at test-first, but its output names no file and location, so it shows no error in the code. The command itself is probably broken, and it would fail again at static-checks after the config is frozen.\n{tail}",
            exit_text(exit)
        ),
        format!(
            "Run `{command}` in the repository and read its output. {} so the command checks the project and names the file and location of each error, commit the fix, then call done.",
            static_command_fix(key, source)
        ),
    )
    .with_cause("static-failed")
}

/// Keep the first and last lines of long output. A command run without its project flags prints
/// pages of usage text, and the reader needs only the edges to see that.
fn head_and_tail(output: &str) -> String {
    const EDGE_LINES: usize = 6;
    const LINE_BYTES: usize = 300;
    const TOTAL_BYTES: usize = 2000;
    let lines: Vec<&str> = output.lines().collect();
    if lines.len() <= 2 * EDGE_LINES && output.len() <= TOTAL_BYTES {
        return output.to_string();
    }
    let edge = |lines: &[&str]| {
        lines
            .iter()
            .map(|line| match line.len() > LINE_BYTES {
                true => format!("{}…", &line[..line.floor_char_boundary(LINE_BYTES)]),
                false => (*line).to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let split = EDGE_LINES.min(lines.len());
    let (head, rest) = lines.split_at(split);
    let (omitted, tail) = rest.split_at(rest.len().saturating_sub(EDGE_LINES));
    format!(
        "{}\n[{} lines omitted: the command printed usage text or other output with no file and location]\n{}",
        edge(head),
        omitted.len(),
        edge(tail)
    )
}

fn static_test_error(key: &str, command: &str, lines: &str) -> PackError {
    PackError::new(
        format!("Static check `{key}` (`{command}`) failed on changed test files.\n{lines}"),
        format!("Fix the test files so `{command}` reports no errors in them other than allowed errors for missing code under test, commit only the test files, then call done."),
    ).with_cause("static-failed")
}

fn test_file_check_budget(
    deadline: Instant,
    key: &str,
    ran: Option<&command::Ran>,
) -> Result<(), PackError> {
    if ran.is_some_and(|ran| ran.exit == Exit::TimedOut)
        || (adlc_base::clock::now() >= deadline && !ran.is_some_and(command::Ran::passed))
    {
        return Err(PackError::new(
            format!("The step time budget ran out while `{key}` ran."),
            "Reduce the check's runtime or split the change, then call done to retry the checks.",
        )
        .with_cause("budget-exhausted"));
    }
    Ok(())
}

fn normalize_output_path(path: &str) -> String {
    path.replace('\\', "/")
        .replace("//?/UNC/", "//")
        .replace("//?/", "")
}

/// Whether a format check's output names `file`, by its relative or its absolute path.
pub fn format_output_names(output: &str, file: &str, absolute: &str) -> bool {
    fn quote(c: char) -> bool {
        matches!(c, '\'' | '"' | '`')
    }
    fn token_start(before: &str) -> bool {
        before
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || quote(c))
    }

    let output = normalize_output_path(output);
    let file = normalize_output_path(file);
    let absolute = normalize_output_path(absolute);
    output.match_indices(&file).any(|(at, _)| {
        let after = &output[at + file.len()..];
        if !after
            .chars()
            .next()
            .is_none_or(|c| c == ':' || c.is_whitespace() || quote(c) || matches!(c, ')' | ','))
        {
            return false;
        }
        let before = &output[..at];
        token_start(before)
            || ["a/", "b/"]
                .iter()
                .any(|prefix| before.strip_suffix(prefix).is_some_and(token_start))
            || output[..at + file.len()]
                .strip_suffix(&absolute)
                .is_some_and(token_start)
    })
}

/// Pretty compiler output can color the path, location and error separately.
pub(crate) fn strip_colors(output: &str) -> std::borrow::Cow<'_, str> {
    if !output.contains("\x1b[") {
        return std::borrow::Cow::Borrowed(output);
    }
    let mut parts = output.split("\x1b[");
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        if let Some(rest) = part
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == ';')
            .strip_prefix('m')
        {
            clean.push_str(rest);
        } else {
            clean.push_str("\x1b[");
            clean.push_str(part);
        }
    }
    std::borrow::Cow::Owned(clean)
}

/// Whether the output has an error with a primary file location, in either form
/// that test-first reads.
pub fn has_located_diagnostic(output: &str) -> bool {
    let output = strip_colors(output);
    output.lines().any(|line| compiler_error(line).is_some())
        || grouped_output_failures(&output, |_| false, &[], &[]).is_some()
}

fn static_output_failures(
    output: &str,
    top: &Path,
    files: &[String],
    allow: &[String],
    refuse: &[String],
) -> Vec<String> {
    let output = strip_colors(output);
    let files: Vec<_> = files
        .iter()
        .map(|file| {
            (
                normalize_output_path(file),
                normalize_output_path(&top.join(file).to_string_lossy()),
            )
        })
        .collect();
    let matches_test = |path: &str| {
        let path = normalize_output_path(path);
        let path = path.strip_prefix("./").unwrap_or(&path);
        files
            .iter()
            .any(|(file, absolute)| path == file || path == absolute)
    };
    if let Some(failures) = grouped_output_failures(&output, matches_test, allow, refuse) {
        return cap_diagnostic_lines(failures);
    }

    // When the compiler gives primary locations, ignore summaries, excerpts and related locations.
    let located = output.lines().any(|line| compiler_error(line).is_some());
    let failures = output.lines().filter(|line| {
        if located {
            compiler_error(line).is_some_and(|(path, diagnostic)| {
                matches_test(path)
                    && (!allow.iter().any(|prefix| diagnostic.starts_with(prefix))
                        || refuse.iter().any(|text| diagnostic.contains(text)))
            })
        } else {
            files
                .iter()
                .any(|(file, absolute)| format_output_names(line, file, absolute))
        }
    });
    cap_diagnostic_lines(failures)
}

fn grouped_output_failures<'a>(
    output: &'a str,
    matches_test: impl Fn(&str) -> bool,
    allow: &[String],
    refuse: &[String],
) -> Option<Vec<&'a str>> {
    let lines: Vec<_> = output.lines().collect();
    let mut headers = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            is_grouped_error(line) || line.starts_with("warning:") || line.starts_with("warning[")
        })
        .peekable();
    let mut located = false;
    let mut failures = Vec::new();
    while let Some((start, header)) = headers.next() {
        let end = headers.peek().map_or(lines.len(), |(index, _)| *index);
        if !is_grouped_error(header) {
            continue;
        }
        let block = &lines[start..end];
        let Some(path) = block[1..]
            .iter()
            .find_map(|line| grouped_primary_path(line))
        else {
            continue;
        };
        located = true;
        if !matches_test(path) {
            continue;
        }
        if allow.iter().any(|prefix| header.starts_with(prefix)) {
            if refuse.is_empty() {
                continue;
            }
            let text = block.join("\n");
            if !refuse.iter().any(|marker| text.contains(marker)) {
                continue;
            }
        }
        failures.extend_from_slice(block);
    }
    located.then_some(failures)
}

fn is_grouped_error(line: &str) -> bool {
    line.starts_with("error:") || line.starts_with("error[")
}

fn grouped_primary_path(line: &str) -> Option<&str> {
    let location = line.trim_start().strip_prefix("--> ")?;
    let (path_and_row, col) = location.rsplit_once(':')?;
    let (path, row) = path_and_row.rsplit_once(':')?;
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (!path.is_empty() && number(row) && number(col)).then_some(path)
}

fn cap_diagnostic_lines<'a>(failures: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    // Leave room for the omission count and its newline within the byte budget.
    const DIAGNOSTIC_BYTES: usize = 4096 - 32;
    const LINE_BYTES: usize = 1000;
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut omitted = 0;
    for line in failures {
        let line = if line.len() > LINE_BYTES {
            let at = line.floor_char_boundary(LINE_BYTES - '…'.len_utf8());
            std::borrow::Cow::Owned(format!("{}…", &line[..at]))
        } else {
            std::borrow::Cow::Borrowed(line)
        };
        let size = line.len() + 1;
        if omitted > 0 || lines.len() == 50 || bytes + size > DIAGNOSTIC_BYTES {
            omitted += 1;
        } else {
            bytes += size;
            lines.push(line.into_owned());
        }
    }
    if omitted > 0 {
        lines.push(format!("and {omitted} more"));
    }
    lines
}

fn compiler_error(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if let Some(found) = line.match_indices("error ").find_map(|(at, _)| {
        let (location, diagnostic) = line.split_at(at);
        let (path, row, col) = if let Some(location) = location.strip_suffix("): ") {
            let (path, coordinates) = location.rsplit_once('(')?;
            let (row, col) = coordinates.split_once(',')?;
            (path, row, col)
        } else {
            let mut parts = location.strip_suffix(" - ")?.rsplitn(3, ':');
            let col = parts.next()?;
            let row = parts.next()?;
            (parts.next()?, row, col)
        };
        (number(row) && number(col)).then_some((path, diagnostic))
    }) {
        return Some(found);
    }
    // `path:row: error: …` and `path:row:col: error: …`, as mypy prints them.
    let at = line.find(": error: ")?;
    let (location, rest) = line.split_at(at);
    let diagnostic = rest.strip_prefix(": ")?;
    let mut path = location;
    let mut numbers = 0;
    while numbers < 4 {
        match path.rsplit_once(':') {
            Some((head, part)) if number(part) => {
                path = head;
                numbers += 1;
            }
            _ => break,
        }
    }
    (numbers > 0 && !path.is_empty()).then_some((path, diagnostic))
}

/// The check of a run that needs no failing test: its ticket says why.
pub(crate) fn without_tests(ctx: &Ctx, ticket: &serde_json::Value) -> Result<(), PackError> {
    config::test_command(ctx.top, config::At::Run(ctx.run_dir))?;
    if ticket["tests"]["skipReason"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(PackError::new(
            "No failing test is required, but tests.skipReason is blank.",
            "Dispatch the planner to say in tests.skipReason why no failing test is needed, or set tests.required to true, then call done.",
        ));
    }
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)
}

/// The check of ADLC-verified config-only exception, without a test claim.
pub(crate) fn config_only(ctx: &Ctx, head: &str) -> Result<(), PackError> {
    config::test_command(ctx.top, config::At::Run(ctx.run_dir))?;
    let ticket = format!(".adlc/changes/{}/ticket.json", ctx.folder);
    test_record::verify_committed_metadata(ctx.top, head, ".adlc/config.json", false)?;
    test_record::verify_committed_metadata(ctx.top, head, &ticket, true)?;
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)
}

/// The check before build when the run does not require a test-first step.
pub fn prepare_without_test_first(ctx: &Ctx) -> Verdict {
    verdict((|| {
        test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
        let ticket =
            ticket::load(&change_dir(ctx).join("ticket.json"), ctx.run).map_err(problems)?;
        if ctx.tests_required || ticket["tests"]["required"] != false {
            let step = test_record::boundary(ctx.run_dir);
            return Err(PackError::new(
                "This run requires a failing test before build.",
                format!("Finish {step}, then call done for build."),
            ));
        }
        without_tests(ctx, &ticket)
    })())
}

enum CheckSource {
    /// A test command. `results` is the fresh file it may write per-test results to.
    /// `ask` is how ADLC asks a known runner to write its results there.
    Test {
        results: Option<PathBuf>,
        ask: Option<crate::test_runner::Ask>,
    },
    Appendix,
    Static {
        pack: &'static manifest::Pack,
        shipped: bool,
        files: Vec<String>,
    },
    /// A check of the repository's own (contract §11.1, "Repository checks"). `files` are
    /// the changed paths that made it run and that still exist, for `{files}`.
    Repository {
        files: Vec<String>,
    },
}

struct CheckCommand {
    id: String,
    label: String,
    command: String,
    source: CheckSource,
}

impl CheckCommand {
    /// Runs a plain test command as [`Self::run`] does, and reads the names of its passed
    /// tests with the failed-test line that the mutation baseline uses.
    fn run_watched(
        &self,
        ctx: &Ctx,
        step: &str,
    ) -> (Result<command::Ran, PackError>, Option<WatchedRun>) {
        let stop = manifest::builtin()
            .ok()
            .and_then(|packs| crate::mutation::stop_at(packs, &self.command))
            .cloned();
        let ran = limits(ctx, step, &self.id).and_then(|limits| {
            let base = test_scope_base(ctx)?;
            let files = write_test_scope_files(ctx)?;
            let env = [
                (
                    crate::test_results::BASE_ENV,
                    std::ffi::OsStr::new(base.as_str()),
                ),
                (crate::test_results::FILES_ENV, files.as_os_str()),
            ];
            let (ran, watched) = command::run_test_watched_with_env(
                ctx.top,
                &self.command,
                &limits,
                stop.clone().map(command::Watch::Collect),
                &env,
            )
            .map_err(|error| setup::program(error, None, &self.label, false))?;
            setup::failed_output(ctx.top, &ran, &limits, &self.label, false)?;
            Ok((ran, watched))
        });
        match ran {
            Ok((ran, watched)) => (Ok(ran), Some((watched, stop))),
            Err(error) => (Err(error), None),
        }
    }

    fn run(&self, ctx: &Ctx, step: &str) -> Result<command::Ran, PackError> {
        let Self {
            id,
            label,
            command,
            source,
        } = self;
        let limits = limits(ctx, step, id)?;
        let ran = match source {
            CheckSource::Test { results, ask } => {
                run_test(ctx, command, &limits, results.as_deref(), ask.as_ref())
                    .map_err(|error| setup::program(error, None, label, false))
            }
            CheckSource::Appendix => command::run(ctx.top, command, &limits),
            CheckSource::Static {
                pack,
                shipped,
                files,
            } => {
                if *shipped {
                    setup::run_planned(ctx.top, pack, label, command, files, true, &limits)
                } else {
                    command::run_args(ctx.top, command, files, &limits)
                        .map_err(|error| setup::program(error, Some(pack), label, true))
                }
            }
            CheckSource::Repository { files } => {
                command::run_args(ctx.top, command, files, &limits)
                    .map_err(|error| setup::program(error, None, label, true))
            }
        }?;
        setup::failed_output(
            ctx.top,
            &ran,
            &limits,
            label,
            matches!(
                source,
                CheckSource::Static { .. } | CheckSource::Repository { .. }
            ),
        )?;
        Ok(ran)
    }

    /// Runs a static or repository check once more in `tree`, an export of the run base,
    /// with the files that exist there (contract §6, "Static checks that failed on the
    /// base"). `None` for any other check.
    fn run_on_base(
        &self,
        ctx: &Ctx,
        step: &str,
        tree: &Path,
    ) -> Option<(String, Result<command::Ran, PackError>)> {
        let (planned, files) = match &self.source {
            CheckSource::Static {
                pack,
                shipped: true,
                files,
            } => (Some(*pack), files),
            CheckSource::Static { files, .. } | CheckSource::Repository { files } => (None, files),
            _ => return None,
        };
        let files: Vec<String> = files
            .iter()
            .filter(|file| tree.join(file).is_file())
            .cloned()
            .collect();
        let id = format!("{}-base", self.id);
        let ran = limits(ctx, step, &id).and_then(|limits| {
            crate::trace::without_tree(|| match planned {
                Some(pack) => setup::run_planned(
                    tree,
                    pack,
                    &self.label,
                    &self.command,
                    &files,
                    true,
                    &limits,
                ),
                None => command::run_args(tree, &self.command, &files, &limits),
            })
        });
        Some((id, ran))
    }
}

/// Whether a command has an unquoted `{files}` or `{packages}` word.
fn uses_files(command: &str) -> bool {
    command::words(command)
        .iter()
        .any(|word| word == "{files}" || word == "{packages}")
}

/// The `testFirst` allow and refuse lists that judge a non-format check at `test-first`.
#[derive(Clone, Debug, Default)]
struct CoverPolicy {
    allow: Vec<String>,
    refuse: Vec<String>,
}

/// One running check in a step, as the covers rules see it.
#[derive(Clone, Debug)]
struct CoverCheck {
    key: String,
    covers: Vec<String>,
    /// The files that the check would check in this step.
    files: Vec<String>,
    uses_files: bool,
    /// The `test-first` policy of a non-format check. `None` for format checks and at
    /// `static-checks`, where the covered check's own judgment is used.
    policy: Option<CoverPolicy>,
}

impl CoverCheck {
    fn is_strict_enough(&self, covered: &Self) -> bool {
        match (&self.policy, &covered.policy) {
            (Some(covering), Some(covered)) => {
                if covering.allow.is_empty() {
                    return true;
                }
                covering
                    .allow
                    .iter()
                    .all(|allow| covered.allow.contains(allow))
                    && covered
                        .refuse
                        .iter()
                        .all(|refuse| covering.refuse.contains(refuse))
            }
            (None, None) => true,
            _ => false,
        }
    }
}

/// The valid covers edges among `checks`: each covering index lists the indexes of the
/// checks that it covers in this step.
fn cover_edges(checks: &[CoverCheck]) -> Vec<Vec<usize>> {
    let mut edges = vec![Vec::new(); checks.len()];
    for (from, covering) in checks.iter().enumerate() {
        for target_key in &covering.covers {
            let Some((to, covered)) = checks
                .iter()
                .enumerate()
                .find(|(_, check)| &check.key == target_key)
            else {
                continue;
            };
            if !covered
                .files
                .iter()
                .all(|file| covering.files.contains(file))
            {
                continue;
            }
            if covering.uses_files && !covered.uses_files {
                continue;
            }
            if !covering.is_strict_enough(covered) {
                continue;
            }
            edges[from].push(to);
        }
    }
    edges
}

/// The keys of checks that another check covers in this step.
fn skipped_keys(checks: &[CoverCheck], edges: &[Vec<usize>]) -> BTreeSet<String> {
    edges
        .iter()
        .flat_map(|targets| targets.iter())
        .map(|&index| checks[index].key.clone())
        .collect()
}

/// The indexes of every check that `from` covers, directly or through other checks.
fn transitive_covered(edges: &[Vec<usize>], from: usize) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut pending: Vec<usize> = edges
        .get(from)
        .map(|targets| targets.to_vec())
        .unwrap_or_default();
    while let Some(index) = pending.pop() {
        if seen.insert(index) {
            pending.extend(edges.get(index).into_iter().flatten().copied());
        }
    }
    seen
}

/// The running root coverers of the check at `target`: the checks that cover it, directly
/// or through other checks, and that no other check covers.
fn covering_roots(edges: &[Vec<usize>], target: usize) -> Vec<usize> {
    let mut parents = vec![Vec::new(); edges.len()];
    for (from, targets) in edges.iter().enumerate() {
        for &to in targets {
            parents[to].push(from);
        }
    }
    let mut ancestors = BTreeSet::new();
    let mut pending: Vec<usize> = parents.get(target).cloned().unwrap_or_default();
    while let Some(index) = pending.pop() {
        if ancestors.insert(index) {
            pending.extend(parents[index].iter().copied());
        }
    }
    ancestors
        .into_iter()
        .filter(|&index| parents[index].is_empty())
        .collect()
}

/// The key of a static or repository check command in a step.
fn check_command_key(check: &CheckCommand) -> Option<String> {
    match &check.source {
        CheckSource::Static { pack, .. } => {
            let name = check.id.strip_prefix(&format!("{}-", pack.id))?;
            Some(format!("{}/{}", pack.id, name))
        }
        CheckSource::Repository { .. } => {
            let (pack, name) = check.id.split_once('-')?;
            Some(format!("{pack}/{name}"))
        }
        _ => None,
    }
}

/// Build the covers view of a static or repository check command.
fn command_cover_check(
    check: &CheckCommand,
    repository_checks: &[config::RepositoryCheck],
) -> Option<CoverCheck> {
    let key = check_command_key(check)?;
    match &check.source {
        CheckSource::Static { pack, files, .. } => {
            let name = key.split_once('/')?.1;
            let definition = pack.static_checks.iter().find(|check| check.id == name)?;
            Some(CoverCheck {
                key,
                covers: definition.covers.clone(),
                files: files.clone(),
                uses_files: uses_files(&check.command),
                policy: None,
            })
        }
        CheckSource::Repository { files } => {
            let repository = repository_checks.iter().find(|check| check.key() == key)?;
            Some(CoverCheck {
                key,
                covers: repository.covers.clone(),
                files: files.clone(),
                uses_files: uses_files(&check.command),
                policy: None,
            })
        }
        _ => None,
    }
}

/// The static-check commands of the repository checks of `repository_checks` that match
/// `changed`, in config order.
fn repository_check_commands(
    top: &Path,
    changed: &[String],
    repository_checks: &[config::RepositoryCheck],
) -> Vec<CheckCommand> {
    let mut commands = Vec::new();
    for repository in repository_checks {
        let matching = repository.matching(changed);
        if matching.is_empty() {
            continue;
        }
        let key = repository.key();
        commands.push(CheckCommand {
            id: key.replace('/', "-"),
            label: format!("Static check `{key}`"),
            command: repository.command.clone(),
            source: CheckSource::Repository {
                files: matching
                    .into_iter()
                    .filter(|path| top.join(path).is_file())
                    .cloned()
                    .collect(),
            },
        });
    }
    commands
}

/// What a watched test command saw, and the failed-test line that it read with.
type WatchedRun = (command::Watched, Option<manifest::StopAt>);

/// The checked HEAD tree, or `None` when it cannot be read. Evidence that names no tree is
/// not saved; the pass cache still keeps the passes.
fn head_tree(top: &Path) -> Option<String> {
    adlc_evidence::subject(top, "HEAD", None)
        .ok()
        .map(|subject| subject.git_tree)
}

/// Saves the passes a step reused for its statement, when HEAD can be read.
fn save_reused_evidence(
    ctx: &Ctx,
    step: &str,
    reused: &[crate::static_overlap::ReusedPass],
) -> Result<(), PackError> {
    if reused.is_empty() {
        return Ok(());
    }
    let Some(tree) = head_tree(ctx.top) else {
        return Ok(());
    };
    crate::static_overlap::save_reused(ctx.run_dir, step, &tree, reused)
}

/// Saves the test results a step reused for its statement, when HEAD can be read.
fn save_reused_test_evidence(
    ctx: &Ctx,
    step: &str,
    reused: &[crate::test_overlap::ReusedResult],
) -> Result<(), PackError> {
    if reused.is_empty() {
        return Ok(());
    }
    let Some(tree) = head_tree(ctx.top) else {
        return Ok(());
    };
    crate::test_overlap::save_reused(ctx.run_dir, step, &tree, reused)
}

/// Joins several refusals into one. The first error keeps its kind and cause; the other
/// messages and next actions follow it.
fn combine_errors(errors: Vec<PackError>) -> PackError {
    let mut iter = errors.into_iter();
    let mut first = iter.next().expect("at least one error");
    for other in iter {
        if !other.message.is_empty() {
            if !first.message.is_empty() {
                first.message.push('\n');
            }
            first.message.push_str(&other.message);
        }
        if !other.next.is_empty() && !first.next.contains(&other.next) {
            if !first.next.is_empty() {
                first.next.push('\n');
            }
            first.next.push_str(&other.next);
        }
    }
    first
}

/// The sentence that a build or static-checks refusal carries so one builder pass fixes
/// every failure.
const FIX_ALL_FAILURES: &str =
    "Fix every failure listed in this refusal, tests and static checks, before the next done.";

fn ensure_fix_all(next: &mut String) {
    if !next.contains(FIX_ALL_FAILURES) {
        if !next.is_empty() {
            next.push(' ');
        }
        next.push_str(FIX_ALL_FAILURES);
    }
}

/// Keeps one passing static command in the run-scoped cache. The cache never refuses.
fn record_static_pass(
    ctx: &Ctx,
    base: &str,
    snapshot: &serde_json::Value,
    step: &str,
    pass: &crate::static_overlap::PassInput,
) {
    crate::static_overlap::record(ctx.top, ctx.run_dir, base, snapshot, step, pass);
}

/// Runs the checks and returns the static and repository checks that passed, with their
/// times, for the pass cache.
fn run_checks_recording(
    ctx: &Ctx,
    step: &str,
    checks: Vec<CheckCommand>,
) -> (Result<(), PackError>, Vec<crate::static_overlap::PassInput>) {
    let mut passed = Vec::new();
    let result = run_checks_with(
        ctx,
        step,
        checks,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(&mut passed),
        None,
        None,
        None,
    );
    (result, passed)
}

/// What a check needs to verify its failed test commands on the run base (contract §6,
/// "Tests that fail the same way on the run base"): the verifier, and the run's own tests
/// when the check keeps no rerun state of its own.
struct VerifyBase {
    verifier: crate::base_failures::Verifier,
    own: Option<Reruns>,
    /// The trace cause that the step sets when the run-base failure rule lets it go on.
    cause: &'static str,
}

/// The next action of a check whose failed tests all fail the same way on the run base.
const ON_BASE_NEXT: &str = "Do not change code or those tests for this: they fail the same way on the run base, before the change. Fix them on the base branch in a separate pull request.";

/// A test module whose tests have a known Cargo target and libtest name prefix.
#[derive(Clone)]
struct StandaloneTestModule {
    path: String,
    package: String,
    target: String,
    module: String,
}

impl StandaloneTestModule {
    fn matches_target(&self, target: &str) -> bool {
        let words: Vec<_> = target.split(' ').collect();
        match words.as_slice() {
            ["-p", package, "--test", name] => *package == self.package && *name == self.target,
            ["--test", name] => *name == self.target,
            // `cargo_failed_test_targets` names the target without its package.
            [name] => *name == self.target,
            _ => false,
        }
    }

    fn contains(&self, test: &crate::test_targets::FailedTest) -> bool {
        self.matches_target(&test.target) && test.name.starts_with(&format!("{}::", self.module))
    }
}

/// A frozen or changed Rust file under a `tests/` folder that is no target of its own and
/// that the pack cannot sort by test name. It can belong only to the integration test
/// targets of its own crate; a failure in another crate or in a library or binary target
/// keeps the kind of that failure.
struct UnsureTestFile {
    path: String,
    targets: Option<crate::test_targets::CrateTestTargets>,
}

impl UnsureTestFile {
    fn can_include(&self, target: &str) -> bool {
        self.targets
            .as_ref()
            .is_none_or(|targets| targets.can_include(target))
    }
}

fn unowned_test_file(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|ext| ext == "rs")
        && (path.starts_with("tests/") || path.contains("/tests/"))
        && crate::test_targets::cargo_target_of(path).is_none()
}

/// The dependency folder names declared by built-in packs (`setup.dependencies` and
/// `mutation.parallel.shared.dir`), such as installed package dependencies.
pub(crate) fn dependency_dir_names() -> Vec<String> {
    let Ok(packs) = manifest::builtin() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for pack in packs {
        if let Some(dir) = pack
            .setup
            .as_ref()
            .and_then(|setup| setup.dependencies.as_deref())
            && !names.iter().any(|seen| seen == dir)
        {
            names.push(dir.to_owned());
        }
        if let Some(dir) = pack
            .mutation
            .parallel
            .as_ref()
            .and_then(|parallel| parallel.shared.as_ref())
            .map(|shared| shared.dir.as_str())
            && !names.iter().any(|seen| seen == dir)
        {
            names.push(dir.to_owned());
        }
    }
    names
}

/// Whether `entry_path` (with file name `name`) is a git-ignored, untracked dependency
/// directory (or symlink to one) declared by a built-in pack. Such a directory holds
/// third-party installed dependencies and may contain symlinks without making a standalone
/// Rust test module ambiguous, provided no tracked file lives under it and no scanned Rust
/// file or Cargo manifest reaches into it.
fn ignored_dependency_entry(
    top: &Path,
    entry_path: &Path,
    name: &str,
    own: &Path,
    dep_dirs: &[String],
) -> bool {
    if !dep_dirs.iter().any(|dir| dir == name) || own.starts_with(entry_path) {
        return false;
    }
    let normalized_top = crate::module_paths::normalize(top);
    let Ok(rel) = entry_path.strip_prefix(&normalized_top) else {
        return false;
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.is_empty() {
        return false;
    }
    let Ok(tracked) = changes::git(top, &["ls-files", "--", &rel]) else {
        return false;
    };
    if !tracked.status.success() || !tracked.stdout.is_empty() {
        return false;
    }
    let Ok(reader) = adlc_evidence::GitReader::open(top) else {
        return false;
    };
    let dir_rel = format!("{rel}/");
    let ignored = |candidate: &str| {
        let mut cmd = reader.check_ignore_command();
        cmd.args(["check-ignore", "-q", "--no-index", "--", candidate]);
        adlc_evidence::git_output(&mut cmd, &[]).is_ok_and(|out| out.status.success())
    };
    ignored(&rel) || ignored(&dir_rel)
}

/// Reuse the Cargo module selection rules, and refuse references that can share the module.
/// A missing file, custom target layout or an unreadable tree is ambiguous.
fn standalone_test_module(top: &Path, path: &str) -> Option<StandaloneTestModule> {
    test_module(top, path, false)
}

/// The test module whose tests have the kind of the test module file `path` at `build`
/// (contract §6, "A test outside the change fails"). With `used`, another module of its
/// target may name the module in its code: only the module's own tests get the kind of
/// the file, and every other failed test of the target keeps the kind of the target.
fn test_module(top: &Path, path: &str, used: bool) -> Option<StandaloneTestModule> {
    let (dir, target, module) = if used {
        crate::test_targets::used_module_of(top, path)?
    } else {
        crate::test_targets::module_of(top, path)?
    };
    let root = top.join(dir);
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let package = crate::test_targets::manifest_package(&manifest)?;
    if crate::test_targets::names_test_targets(&manifest) {
        // Accept the common single explicit integration target, but not a layout whose
        // other targets or custom paths could include this module as well.
        let mut sections = manifest.split("[[test]]");
        sections.next()?;
        let section = sections.next()?;
        if sections.next().is_some() {
            return None;
        }
        let lines: Vec<_> = section
            .lines()
            .take_while(|line| !line.trim_start().starts_with('['))
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        if lines.len() != 2
            || !lines.contains(&format!("name = \"{target}\"").as_str())
            || !lines.contains(&format!("path = \"tests/{target}/main.rs\"").as_str())
        {
            return None;
        }
    }
    let own = top.join(path);
    let main = root.join("tests").join(&target).join("main.rs");
    let source = std::fs::read_to_string(&own).ok()?;
    // Another module can call a macro that a used module defines, by a path such as
    // `crate::<module>::mk!`, and so make a test of its own from the change. A used
    // module with a `macro_rules` definition is therefore ambiguous.
    if source.contains("macro_export")
        || source.contains("macro_use")
        || has_include(&source)
        || (used && source.contains("macro_rules"))
    {
        return None;
    }
    // Only accept an entry point made of top-level module declarations. In particular,
    // a declaration inside another module would have a different libtest name prefix.
    let main_text = std::fs::read_to_string(&main).ok()?;
    if main_text.lines().any(|line| {
        let line = line.trim();
        !(line.is_empty()
            || line.starts_with("//")
            || (line.starts_with("mod ") && line.ends_with(';'))
            || (line.starts_with("#[path = ") && line.ends_with(']')))
    }) {
        return None;
    }
    // A different package can include this file by path, so inspect the repository,
    // not only the package that owns the ordinary module declaration. A file includes
    // this one only by a path that resolves to it: a source module of the same name
    // does not (`module_paths`).
    let own = crate::module_paths::normalize(&own);
    let main = crate::module_paths::normalize(&main);
    let dep_dirs = dependency_dir_names();
    let mut skipped_dirs: Vec<PathBuf> = Vec::new();
    let mut scanned_rust: Vec<PathBuf> = Vec::new();
    let mut scanned_manifests: Vec<PathBuf> = Vec::new();
    let mut pending = vec![top.to_path_buf()];
    let mut count = 0;
    while let Some(folder) = pending.pop() {
        if !folder.exists() {
            continue;
        }
        for entry in std::fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            let file = crate::module_paths::normalize(&entry.path());
            let entry_name = entry.file_name();
            if (kind.is_dir() || kind.is_symlink())
                && entry_name
                    .to_str()
                    .is_some_and(|name| ignored_dependency_entry(top, &file, name, &own, &dep_dirs))
            {
                skipped_dirs.push(file);
                continue;
            }
            if kind.is_symlink() {
                return None;
            }
            if kind.is_dir() {
                if !matches!(entry_name.to_str(), Some(".git" | ".adlc" | "target")) {
                    pending.push(file);
                }
            } else if file.extension().is_some_and(|ext| ext == "rs") && file != own {
                count += 1;
                if count > 4096 {
                    return None;
                }
                let text = std::fs::read_to_string(&file).ok()?;
                let text = if file == main {
                    text.lines()
                        .filter(|line| line.trim_end() != format!("mod {module};"))
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    text
                };
                if crate::module_paths::rust_includes(&file, &text, &own, &module) {
                    return None;
                }
                scanned_rust.push(file);
            } else if file.file_name().is_some_and(|name| name == "Cargo.toml") {
                let text = std::fs::read_to_string(&file).ok()?;
                if crate::module_paths::manifest_includes(&file, &text, &own) {
                    return None;
                }
                scanned_manifests.push(file);
            }
        }
    }
    // If any ignored dependency folder was skipped, verify that no scanned Rust file or
    // Cargo manifest reaches into it (preventing indirect includes through skipped files).
    if !skipped_dirs.is_empty() {
        for file in &scanned_rust {
            let text = std::fs::read_to_string(file).ok()?;
            if skipped_dirs
                .iter()
                .any(|dir| crate::module_paths::rust_reaches_dir(file, &text, dir))
            {
                return None;
            }
        }
        for file in &scanned_manifests {
            let text = std::fs::read_to_string(file).ok()?;
            if skipped_dirs
                .iter()
                .any(|dir| crate::module_paths::manifest_reaches_dir(file, &text, dir))
            {
                return None;
            }
        }
    }
    Some(StandaloneTestModule {
        path: path.to_string(),
        package,
        target,
        module,
    })
}

fn has_include(text: &str) -> bool {
    text.match_indices("include").any(|(at, _)| {
        let before = at
            .checked_sub(1)
            .and_then(|index| text.as_bytes().get(index));
        !before.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            && text[at + "include".len()..].trim_start().starts_with('!')
    })
}

/// Whether the whole output of a failed test command names exactly the failed tests
/// `found` (contract §6, "A test outside the change fails": a complete report). `output`
/// is the full log, which must be under its size limit. ADLC holds the whole standard
/// error, no process held the output open after the exit, every line that names a failed
/// target agrees with `found`, and each `failures:` list has the count of its summary.
fn complete_report(
    command: &str,
    ran: &command::Ran,
    output: &str,
    found: &crate::test_targets::FailedTests,
) -> bool {
    if crate::nextest::is_nextest_run(command) {
        return ran.stderr.is_some()
            && !ran.late_output
            && crate::nextest::is_complete(output, found);
    }
    let agrees = |text: &str| {
        let named = crate::test_targets::cargo_named_failures(text);
        named.lists <= usize::from(!found.fail_fast)
            && named.targets.iter().all(|target| {
                found
                    .tests
                    .iter()
                    .any(|test| test.integration_target() == Some(target))
            })
    };
    ran.stderr.as_deref().is_some_and(agrees)
        && agrees(output)
        && !ran.late_output
        && complete_named_failures(output, found.tests.len())
}

/// The named-failure reader selects the names, but does not compare their count to
/// libtest's summaries. A partial list cannot classify the omitted tests.
fn complete_named_failures(output: &str, names: usize) -> bool {
    let mut total = 0usize;
    let mut list: Option<usize> = None;
    for line in output.lines() {
        let line = crate::mutation::test_report::strip_csi(line);
        let line = line.trim_end();
        if line == "failures:" {
            list = Some(0);
        } else if let Some(summary) = line.strip_prefix("test result: FAILED.") {
            let Some(count) = summary.split(';').find_map(|part| {
                part.trim()
                    .strip_suffix(" failed")
                    .and_then(|count| count.parse::<usize>().ok())
            }) else {
                return false;
            };
            if count == 0 || list.take() != Some(count) {
                return false;
            }
            let Some(next) = total.checked_add(count) else {
                return false;
            };
            total = next;
        } else if !line.is_empty() && list.is_some() {
            match line.strip_prefix("    ") {
                Some(name) if crate::test_targets::test_name(name) => {
                    list = list.and_then(|count| count.checked_add(1));
                }
                _ => list = None,
            }
        }
    }
    total > 0 && total == names
}

/// The test files of this run that a rerun must never hide, and the flaky passes
/// that the build check found (contract §6, "`build`: a failed test command").
struct Reruns {
    /// Cargo test targets of the frozen tests and of every test file the change touches.
    protected: BTreeSet<String>,
    /// Cargo test targets of the frozen tests.
    frozen: BTreeSet<String>,
    /// Cargo test targets of the test files that the change touches.
    changed: BTreeSet<String>,
    /// The frozen paths and the paths that the change touches, to find where a failed unit
    /// test is defined.
    frozen_files: Vec<String>,
    changed_files: Vec<String>,
    /// Standalone modules can be classified only from complete named failures.
    frozen_modules: Vec<StandaloneTestModule>,
    changed_modules: Vec<StandaloneTestModule>,
    flaky: Vec<adlc_evidence::FlakyRerun>,
    /// The test commands that passed at their first try, which mutation may use as its
    /// classic baseline on the same tree.
    baselines: Vec<crate::mutation::build_baseline::Run>,
    /// The frozen or changed Rust files under a `tests/` folder that are no target of their
    /// own, such as a shared helper module, with the integration test targets of their crate
    /// that can include them. A failure in another target or crate keeps its normal kind.
    unsure: Vec<UnsureTestFile>,
    /// The failed test targets of test commands that did not pass, by kind.
    failed: crate::test_failure::TestFailure,
    /// The tests that failed at `test-first` outside the run's own tests.
    before: Option<crate::test_failure::BeforeChange>,
    /// The failed tests of the recorded head of a retroactive run, when `base-proof` named
    /// them (contract §6, "`base-proof`: a red head").
    head_failures: Vec<String>,
}

/// Whether the run's change adds or edits `test`, by the kinds of "A test outside the
/// change fails". Used by the base-proof red-base rule.
pub(crate) fn changed_test_kind(
    ctx: &Ctx,
    changed: &[String],
    test: &crate::test_targets::FailedTest,
) -> (bool, bool) {
    if changed.is_empty() {
        return (false, false);
    }
    Reruns::new(ctx, changed)
        .map(|reruns| reruns.kind_of(ctx, test))
        .unwrap_or((false, false))
}

/// Whether `test` is outside the change of the run, by the kinds of "A test outside the
/// change fails".
pub(crate) fn test_outside_change(
    ctx: &Ctx,
    changed: &[String],
    test: &crate::test_targets::FailedTest,
) -> bool {
    Reruns::new(ctx, changed)
        .map(|reruns| reruns.outside(ctx, test))
        .unwrap_or(false)
}

enum Rerun {
    /// The pack cannot select the failed test files, or one of them is protected.
    None,
    /// Passed on rerun. When a fail-fast command ran the whole command once more and passed,
    /// the second element holds `(whole_command_id, whole_ran)` so related-test counts update
    /// from the complete passing run.
    Passed(Box<(adlc_evidence::FlakyRerun, Option<(String, command::Ran)>)>),
    Failed(String),
}

impl Reruns {
    fn new(ctx: &Ctx, changed: &[String]) -> Result<Self, PackError> {
        let targets = |paths: &[String]| -> BTreeSet<String> {
            paths
                .iter()
                .filter_map(|path| crate::test_targets::cargo_target_of(path))
                .collect()
        };
        let frozen_paths: Vec<String> = Record::at_with(ctx, Some(changed))?
            .files()
            .iter()
            .map(|file| file.path.clone())
            .collect();
        let mut unsure: Vec<UnsureTestFile> = Vec::new();
        let mut frozen_modules = Vec::new();
        let mut changed_modules = Vec::new();
        for (paths, modules) in [
            (&frozen_paths[..], &mut frozen_modules),
            (changed, &mut changed_modules),
        ] {
            for path in paths.iter().filter(|path| unowned_test_file(path)) {
                // A standalone module sorts its own tests. A used module does the same, and
                // a test of a module that names it keeps the kind of the target and can go
                // to the base check.
                let found =
                    test_module(ctx.top, path, false).or_else(|| test_module(ctx.top, path, true));
                if let Some(found) = found {
                    modules.push(found);
                } else if !unsure.iter().any(|known| known.path == *path) {
                    let targets = crate::test_targets::crate_dir_of(path)
                        .and_then(|dir| crate::test_targets::crate_test_targets(ctx.top, dir));
                    unsure.push(UnsureTestFile {
                        path: path.clone(),
                        targets,
                    });
                }
            }
        }
        let frozen = targets(&frozen_paths);
        let changed_files = changed.to_vec();
        let changed = targets(changed);
        Ok(Self {
            protected: frozen.union(&changed).cloned().collect(),
            frozen,
            changed,
            frozen_files: frozen_paths,
            changed_files,
            frozen_modules,
            changed_modules,
            flaky: Vec::new(),
            baselines: Vec::new(),
            unsure,
            failed: crate::test_failure::TestFailure::default(),
            before: crate::test_failure::before_change(ctx.run_dir),
            head_failures: crate::head_failures::names_in(ctx.run_dir),
        })
    }

    /// The failed tests of `check` when every one of them failed at `test-first` and none
    /// is a test that the run wrote or changed (contract §6, "Tests that failed before the
    /// change"). `None` when the pack cannot name every failed test, or any other test
    /// failed.
    fn failed_before(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
    ) -> Option<Vec<String>> {
        let before = self.before.as_ref()?;
        if !self.unsure.is_empty()
            || !matches!(check.source, CheckSource::Test { .. })
            || !matches!(ran.exit, Exit::Code(_))
        {
            return None;
        }
        let output = full_output(ctx, step, check, ran);
        let found = crate::test_targets::cargo_failed_tests(&check.command, &output)?;
        // A standalone test module sorts its tests only from a complete report. A
        // nextest command also needs a complete report to record failures by target.
        if (self.has_modules() || crate::nextest::is_nextest_run(&check.command))
            && !self.complete(ctx, step, check, ran, &found)
        {
            return None;
        }
        let mut names = Vec::new();
        for test in &found.tests {
            if self.kind_of(ctx, test) != (false, false) || !before.has(test) {
                return None;
            }
            if !names.contains(&test.name) {
                names.push(test.name.clone());
            }
        }
        Some(names)
    }

    fn has_modules(&self) -> bool {
        !self.frozen_modules.is_empty() || !self.changed_modules.is_empty()
    }

    /// Whether the log of `check` is under its size limit and names exactly `found`
    /// ([`complete_report`]).
    fn complete(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
        found: &crate::test_targets::FailedTests,
    ) -> bool {
        std::fs::read(log_path(ctx, step, &check.id))
            .ok()
            .filter(|bytes| bytes.len() < command::LOG_BYTES)
            .is_some_and(|bytes| {
                complete_report(&check.command, ran, &String::from_utf8_lossy(&bytes), found)
            })
    }

    /// Records failed targets and tests. A standalone module needs complete named failures;
    /// a target alone cannot distinguish its tests from other tests in that target.
    fn note_failure(
        &mut self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
    ) -> (Vec<String>, Vec<String>) {
        if !matches!(check.source, CheckSource::Test { .. }) || !matches!(ran.exit, Exit::Code(_)) {
            return (Vec::new(), Vec::new());
        }
        let modules: Vec<StandaloneTestModule> = self
            .frozen_modules
            .iter()
            .chain(&self.changed_modules)
            .cloned()
            .collect();
        let complete_log = std::fs::read(log_path(ctx, step, &check.id))
            .ok()
            .filter(|bytes| bytes.len() < command::LOG_BYTES);
        let output = complete_log.as_ref().map_or_else(
            || ran.tail.clone(),
            |bytes| String::from_utf8_lossy(bytes).into_owned(),
        );
        let found =
            crate::test_targets::cargo_failed_tests(&check.command, &output).or_else(|| {
                crate::test_targets::cargo_identified_failed_tests(&check.command, &output)
            });
        if !self.unsure.is_empty() || !modules.is_empty() {
            let complete = found.as_ref().filter(|found| {
                complete_log.is_some()
                    && complete_report(&check.command, ran, &output, found)
                    && found.tests.iter().all(|test| {
                        let (frozen, changed) = self.kind_of(ctx, test);
                        let recorded = &self.failed.tests;
                        let conflicts = if frozen || changed {
                            recorded.untouched.contains(&test.name)
                        } else {
                            recorded.frozen.contains(&test.name)
                                || recorded.changed.contains(&test.name)
                        };
                        !conflicts
                            && found.tests.iter().all(|other| {
                                test.name != other.name
                                    || (frozen, changed) == self.kind_of(ctx, other)
                            })
                    })
            });
            if self.unsure.is_empty()
                && let Some(found) = complete
            {
                let mut named = Vec::new();
                for test in &found.tests {
                    let (frozen, changed) = self.kind_of(ctx, test);
                    if !frozen && !changed && !named.contains(&test.name) {
                        named.push(test.name.clone());
                    }
                    self.failed.add_test(test.name.clone(), frozen, changed);
                }
                return (Vec::new(), named);
            }
            // A failure keeps its kind unless its target can include one of these files.
            let mut untouched = Vec::new();
            let mut named = Vec::new();
            if let Some(found) = complete {
                for test in &found.tests {
                    let paths = self.unclassified_for_test(&modules, test);
                    if !paths.is_empty() {
                        self.add_unclassified(paths);
                        continue;
                    }
                    let (frozen, changed) = self.kind_of(ctx, test);
                    if !frozen && !changed && !named.contains(&test.name) {
                        named.push(test.name.clone());
                    }
                    self.failed.add_test(test.name.clone(), frozen, changed);
                }
                return (untouched, named);
            }
            if let Some(targets) = crate::test_targets::cargo_failed_test_targets(
                &check.command,
                ran.stderr.as_deref(),
                &ran.tail,
            )
            .or_else(|| {
                crate::test_targets::cargo_identified_failed_test_targets(&check.command, &output)
            }) {
                for target in targets {
                    let paths = self.unclassified_for_target(&modules, &target);
                    if !paths.is_empty() {
                        self.add_unclassified(paths);
                        continue;
                    }
                    let frozen = self.frozen.contains(&target);
                    let changed = self.changed.contains(&target);
                    if !frozen && !changed {
                        untouched.push(target.clone());
                    }
                    self.failed.add(target, frozen, changed);
                }
                return (untouched, named);
            }
            // Without a report that names the failed targets, any target can be the one.
            let paths: Vec<String> = self
                .unsure
                .iter()
                .map(|file| file.path.clone())
                .chain(modules.iter().map(|module| module.path.clone()))
                .collect();
            self.add_unclassified(paths);
            return (Vec::new(), Vec::new());
        }
        let mut untouched = Vec::new();
        if let Some(failed) = crate::test_targets::cargo_failed_test_targets(
            &check.command,
            ran.stderr.as_deref(),
            &ran.tail,
        )
        .or_else(|| {
            crate::test_targets::cargo_identified_failed_test_targets(&check.command, &output)
        }) {
            for target in failed {
                let frozen = self.frozen.contains(&target);
                let changed = self.changed.contains(&target);
                if !frozen && !changed {
                    untouched.push(target.clone());
                }
                self.failed.add(target, frozen, changed);
            }
        }
        let mut named = Vec::new();
        if let Some(found) = found {
            for test in found.tests {
                let (frozen, changed) = self.kind_of(ctx, &test);
                let listed = test
                    .integration_target()
                    .is_some_and(|target| untouched.iter().any(|t| t == target));
                if !frozen && !changed && !listed && !named.contains(&test.name) {
                    named.push(test.name.clone());
                }
                self.failed.add_test(test.name, frozen, changed);
            }
        }
        (untouched, named)
    }

    fn unclassified_for_test(
        &self,
        modules: &[StandaloneTestModule],
        test: &crate::test_targets::FailedTest,
    ) -> Vec<String> {
        let mut paths = Vec::new();
        for module in modules {
            if module.contains(test) {
                paths.push(module.path.clone());
            }
        }
        for file in &self.unsure {
            if file.can_include(&test.target) {
                paths.push(file.path.clone());
            }
        }
        paths.sort();
        paths.dedup();
        paths
    }

    fn unclassified_for_target(
        &self,
        modules: &[StandaloneTestModule],
        target: &str,
    ) -> Vec<String> {
        let mut paths = Vec::new();
        for module in modules {
            if module.matches_target(target) {
                paths.push(module.path.clone());
            }
        }
        for file in &self.unsure {
            if file.can_include(target) {
                paths.push(file.path.clone());
            }
        }
        paths.sort();
        paths.dedup();
        paths
    }

    fn add_unclassified(&mut self, paths: Vec<String>) {
        for path in paths {
            if !self.failed.unclassified.contains(&path) {
                self.failed.unclassified.push(path);
            }
        }
    }

    /// Whether `test` is a test that the run froze, and whether the change touches it. An
    /// integration test counts by its target. A unit test counts by the frozen or changed
    /// Rust files that define a function of its name, so a name it shares with a frozen or
    /// changed test makes it one of the run's own tests.
    fn kind_of(&self, ctx: &Ctx, test: &crate::test_targets::FailedTest) -> (bool, bool) {
        // A head failure of a retroactive run is work for the builder, also when its test file
        // is outside the change (contract §6, "`base-proof`: a red head").
        if self.head_failures.iter().any(|name| name == &test.name) {
            return (false, true);
        }
        // A Vitest name `<file> > <suite> > <test>` is the run's by its file.
        if let Some((file, _)) = test.name.split_once(" > ") {
            let file = file.trim();
            let own = |files: &[String]| {
                files
                    .iter()
                    .any(|own| own == file || own.ends_with(&format!("/{file}")))
            };
            return (own(&self.frozen_files), own(&self.changed_files));
        }
        if let Some(target) = test.integration_target() {
            return (
                self.frozen.contains(target)
                    || self
                        .frozen_modules
                        .iter()
                        .any(|module| module.contains(test)),
                self.changed.contains(target)
                    || self
                        .changed_modules
                        .iter()
                        .any(|module| module.contains(test)),
            );
        }
        let function = test.name.rsplit("::").next().unwrap_or(&test.name);
        (
            defines_function(ctx.top, &self.frozen_files, function),
            defines_function(ctx.top, &self.changed_files, function),
        )
    }

    /// Whether the base check may call `test` a test outside the change (contract §6, "Tests
    /// that fail the same way on the run base"). It is no test of test-first and no test that
    /// the change adds or edits. While the change holds a shared test file (`unsure`), any
    /// target can use that file, so a test with the name of a function that a frozen or
    /// changed Rust file defines is the run's own test, whatever its target.
    fn outside(&self, ctx: &Ctx, test: &crate::test_targets::FailedTest) -> bool {
        if self.kind_of(ctx, test) != (false, false) {
            return false;
        }
        if self.unsure.is_empty() {
            return true;
        }
        let function = test.name.rsplit("::").next().unwrap_or(&test.name);
        !defines_function(ctx.top, &self.frozen_files, function)
            && !defines_function(ctx.top, &self.changed_files, function)
    }

    /// Rerun only the failed test files of `check` once.
    fn attempt(&self, ctx: &Ctx, step: &str, check: &CheckCommand, ran: &command::Ran) -> Rerun {
        // A run that ADLC stopped at its time limit or by a signal named no failed
        // test files, and the tests after the stop never ran.
        let Exit::Code(exit) = ran.exit else {
            return Rerun::None;
        };
        if !matches!(check.source, CheckSource::Test { .. }) {
            return Rerun::None;
        }
        if !crate::command::is_cargo_command(&check.command) {
            return self.attempt_js(ctx, step, check, ran, exit);
        }
        if !self.unsure.is_empty() {
            return Rerun::None;
        }
        // A rerun of a whole target can include a standalone test module of the run and
        // turn its failure into a pass. Only a rerun by name can leave the module out.
        if self.has_modules() {
            return self.attempt_by_name(ctx, step, check, ran, exit);
        }
        // Cargo prints its list on standard error. The mixed output can end with a line of
        // standard output that a reader thread delivered late.
        let Some(failed) = ran
            .stderr
            .as_deref()
            .and_then(|stderr| crate::test_targets::cargo_failed_targets(&check.command, stderr))
            .or_else(|| crate::test_targets::cargo_failed_targets(&check.command, &ran.tail))
        else {
            return self.attempt_by_name(ctx, step, check, ran, exit);
        };
        if failed.iter().any(|target| self.protected.contains(target)) {
            return Rerun::None;
        }
        // The end of the output chose the targets. Every other line must agree with it.
        if !self.output_names_only(ctx, step, check, ran, &failed, 1) {
            return Rerun::None;
        }
        let command = crate::test_targets::cargo_rerun(&check.command, &failed);
        let rerun = CheckCommand {
            id: format!("{}-rerun", check.id),
            label: format!("{} (rerun of the failed test files)", check.label),
            command: command.clone(),
            // The rerun covers no frozen test, so the first run's results still prove them.
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        };
        let log = |id: &str| flaky_log(ctx, step, id, ran);
        let first_log = log(&check.id);
        match crate::trace::command_rerun(|| rerun.run(ctx, step)) {
            Ok(second) if second.passed() => Rerun::Passed(Box::new((
                adlc_evidence::FlakyRerun {
                    command: check.command.clone(),
                    exit,
                    failed,
                    rerun: command,
                    first_log,
                    rerun_log: flaky_log(ctx, step, &rerun.id, &second),
                },
                None,
            ))),
            Ok(second) => Rerun::Failed(format!(
                "The rerun of only the failed test files (`{command}`) failed too, so this is a real failure.\n{}",
                shown_output(ctx, step, &rerun, &second)
            )),
            Err(error) => Rerun::Failed(format!(
                "The rerun of only the failed test files (`{command}`) did not run, so this counts as a real failure: {error}"
            )),
        }
    }

    /// Whether `file`, as a test runner names it, can be one of the run's test files. A runner
    /// can name a file from its own root, such as a package folder, so a run file whose path
    /// ends with `file` counts too.
    fn own_js_file(&self, ctx: &Ctx, file: &str) -> bool {
        let test = crate::test_targets::FailedTest {
            target: file.to_owned(),
            name: format!("{file} > "),
        };
        self.kind_of(ctx, &test) != (false, false)
    }

    /// The path of the runner file `file` from the repository top. A runner can name a file
    /// from its own root, such as a package folder.
    fn repository_path(&self, ctx: &Ctx, file: &str) -> Option<String> {
        let clean = file.replace('\\', "/");
        let clean = clean.strip_prefix("./").unwrap_or(&clean).to_owned();
        if clean.starts_with('/')
            || clean
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return None;
        }
        if ctx.top.join(&clean).is_file() {
            return Some(clean);
        }
        let out = crate::changes::git(ctx.top, &["ls-files", "-z"]).ok()?;
        if !out.status.success() {
            return None;
        }
        let suffix = format!("/{clean}");
        let listed = String::from_utf8_lossy(&out.stdout);
        let matches: Vec<&str> = listed
            .split('\0')
            .filter(|path| !path.is_empty() && (*path == clean || path.ends_with(&suffix)))
            .take(2)
            .collect();
        match matches.as_slice() {
            [one] => Some((*one).to_owned()),
            _ => None,
        }
    }

    /// Whether the failed test file `file` imports a file that the change touches. ADLC
    /// cannot tell what such a test checks from the change, so it does not rerun it.
    fn imports_changed(&self, ctx: &Ctx, file: &str) -> bool {
        let Some(rel) = self.repository_path(ctx, file) else {
            return true;
        };
        let Ok(meta) = std::fs::metadata(ctx.top.join(&rel)) else {
            return true;
        };
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return true;
        }
        let Ok(bytes) = std::fs::read(ctx.top.join(&rel)) else {
            return true;
        };
        self.changed_files
            .iter()
            .any(|changed| changed != &rel && crate::test_imports::uses(&rel, &bytes, changed))
    }

    /// Rerun a failed Vitest, Jest or task-runner test command once (contract §6, "`build`: a
    /// failed test command"). ADLC must name each failed test from the Vitest failure
    /// headers, and the Vitest summaries must count exactly those. No failed test may be in a
    /// test file of the run. A direct or plain-script `vitest run` or `jest` command reruns only
    /// the failed test files, with fewer workers. Any other command runs once more as
    /// configured, and must pass as a whole.
    fn attempt_js(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
        exit: i32,
    ) -> Rerun {
        // A process that outlived the command can write below the runner's last line.
        if ran.late_output {
            return Rerun::None;
        }
        let output = saved_output(ctx, step, &check.id, ran);
        let names = crate::failed_tests::names_of(&check.command, &output);
        let header_files: Vec<&str> = names
            .iter()
            .filter_map(|name| name.split_once(" > ").map(|(file, _)| file.trim()))
            .collect();
        let (results, ask) = match &check.source {
            CheckSource::Test { results, ask } => (results.clone(), ask.clone()),
            _ => (None, None),
        };
        // A runner form writes the failed files to the results file. Without one, the Vitest
        // failure headers name them. A results file that the runner wrote must agree with the
        // headers when they are present.
        let from_results: Option<Vec<String>> = match (&results, &ask) {
            (Some(path), Some(ask)) if ask.format == crate::test_results::JEST_JSON => {
                match std::fs::symlink_metadata(path) {
                    Ok(meta) if !meta.file_type().is_file() => return Rerun::None,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(_) => return Rerun::None,
                    Ok(_) => match std::fs::read_to_string(path) {
                        Ok(text) if !text.trim().is_empty() => {
                            match crate::test_results::failed_files(ctx.top, &text, &ask.format) {
                                Ok(files) if !files.is_empty() => Some(files),
                                _ => return Rerun::None,
                            }
                        }
                        Ok(_) => None,
                        Err(_) => return Rerun::None,
                    },
                }
            }
            _ => None,
        };
        let files: Vec<String> = if let Some(files) = from_results {
            if !names.is_empty()
                && (header_files.len() != names.len()
                    || crate::failed_tests::vitest_failed_count(&output) != Some(names.len())
                    || !header_files.iter().all(|file| {
                        files
                            .iter()
                            .any(|path| path == file || path.ends_with(&format!("/{file}")))
                    }))
            {
                return Rerun::None;
            }
            files
        } else {
            if names.is_empty()
                || header_files.len() != names.len()
                || crate::failed_tests::vitest_failed_count(&output) != Some(names.len())
            {
                return Rerun::None;
            }
            let mut unique: Vec<String> = Vec::new();
            for file in &header_files {
                if !unique.iter().any(|known| known == file) {
                    unique.push((*file).to_owned());
                }
            }
            unique
        };
        if files
            .iter()
            .any(|file| self.own_js_file(ctx, file) || self.imports_changed(ctx, file))
        {
            return Rerun::None;
        }
        // A runner names files from its own root. Only files that exist from the repository
        // top can narrow the command.
        let narrow: Vec<&str> = if files.iter().all(|file| ctx.top.join(file).is_file()) {
            files.iter().map(String::as_str).collect()
        } else {
            Vec::new()
        };
        let (command, narrowed) = crate::test_targets::js_failed_rerun(
            ctx.top,
            &check.command,
            &narrow,
            crate::test_targets::fewer_test_threads(),
        );
        let rerun = if narrowed {
            CheckCommand {
                id: format!("{}-rerun", check.id),
                label: format!("{} (rerun of the failed test files)", check.label),
                command: command.clone(),
                // The rerun covers no frozen test, so the first run's results still prove them.
                source: CheckSource::Test {
                    results: None,
                    ask: None,
                },
            }
        } else {
            // The whole run writes the results that prove the frozen tests afresh.
            if let Some(path) = &results
                && let Err(error) = std::fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Rerun::Failed(format!(
                    "ADLC cannot remove the first run's test results file before it runs the test command once more: {error}. This counts as a real failure."
                ));
            }
            CheckCommand {
                id: format!("{}-full", check.id),
                label: format!("{} (whole command once more)", check.label),
                command: command.clone(),
                source: CheckSource::Test { results, ask },
            }
        };
        let first_log = flaky_log(ctx, step, &check.id, ran);
        match crate::trace::command_rerun(|| rerun.run(ctx, step)) {
            Ok(second) if second.passed() => {
                let mut failed = if names.is_empty() {
                    files.clone()
                } else {
                    names.clone()
                };
                failed.sort();
                failed.dedup();
                let rerun_log = flaky_log(ctx, step, &rerun.id, &second);
                let whole = (!narrowed).then(|| (rerun.id.clone(), second));
                Rerun::Passed(Box::new((
                    adlc_evidence::FlakyRerun {
                        command: check.command.clone(),
                        exit,
                        failed,
                        rerun: command,
                        first_log,
                        rerun_log,
                    },
                    whole,
                )))
            }
            Ok(second) => Rerun::Failed(format!(
                "The rerun (`{command}`) failed too, so this is a real failure.\n{}",
                shown_output(ctx, step, &rerun, &second)
            )),
            Err(error) => Rerun::Failed(format!(
                "The rerun (`{command}`) did not run, so this counts as a real failure: {error}"
            )),
        }
    }

    /// Whether the whole output of a failed test command names only `allowed` as failed
    /// integration test targets, in at most `lists` failed-target lists (contract §11.1,
    /// "Rerun of failed test files"). The run's tests print into this output, so text at
    /// its end alone proves nothing: a rerun needs every line to agree.
    ///
    /// ADLC reads the standard error from its own memory, because the log file is in
    /// the run folder. It reads the log too, for a list that a program printed elsewhere.
    fn output_names_only(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
        allowed: &[String],
        lists: usize,
    ) -> bool {
        // A process that outlived the command can write below Cargo's last line.
        if ran.late_output {
            return false;
        }
        // Cut output can hide a line that names one of the run's own tests.
        let Some(stderr) = &ran.stderr else {
            return false;
        };
        let log = full_output(ctx, step, check, ran);
        [stderr.as_str(), log.as_str()].into_iter().all(|output| {
            let named = crate::test_targets::cargo_named_failures(output);
            named.lists <= lists
                && named
                    .targets
                    .iter()
                    .all(|target| allowed.contains(target) && !self.protected.contains(target))
        })
    }

    /// Rerun the failed tests of `check` once, alone, by name, when every one of them is
    /// outside the change and outside the frozen set (contract §6, "`build`: a failed test
    /// command"). A fail-fast command never ran the targets after the failed one, so after
    /// the failed tests pass alone, the whole command runs once more, with fewer test
    /// threads, and must pass too.
    fn attempt_by_name(
        &self,
        ctx: &Ctx,
        step: &str,
        check: &CheckCommand,
        ran: &command::Ran,
        exit: i32,
    ) -> Rerun {
        if !self.unsure.is_empty() {
            return Rerun::None;
        }
        let output = full_output(ctx, step, check, ran);
        let nextest = crate::nextest::is_nextest_run(&check.command);
        let (found, identified) =
            match crate::test_targets::cargo_failed_tests(&check.command, &output) {
                Some(found) => (found, false),
                None => match crate::test_targets::cargo_identified_failed_tests(
                    &check.command,
                    &output,
                ) {
                    Some(found) => (found, true),
                    None => return Rerun::None,
                },
            };
        // A test of a standalone test module, a filtered command or a nextest command
        // that runs to its end needs a complete report so no omitted failure can be
        // masked. A fail-fast nextest run that hides tests runs the whole command again
        // after the failed tests pass alone.
        if (self.has_modules() || identified || (nextest && !found.fail_fast))
            && !self.complete(ctx, step, check, ran, &found)
        {
            return Rerun::None;
        }
        if found.tests.iter().any(|test| {
            let (frozen, changed) = self.kind_of(ctx, test);
            frozen || changed
        }) {
            return Rerun::None;
        }
        // Every line that names a failed test file must name a target read above.
        let targets: Vec<String> = found
            .tests
            .iter()
            .filter_map(|test| test.integration_target().map(str::to_owned))
            .collect();
        let lists = usize::from(!found.fail_fast);
        if !self.output_names_only(ctx, step, check, ran, &targets, lists) {
            return Rerun::None;
        }
        let Some(alone) = crate::test_targets::failed_tests_rerun(&check.command, &found.tests)
        else {
            return Rerun::None;
        };
        let rerun = CheckCommand {
            id: format!("{}-rerun", check.id),
            label: format!("{} (rerun of the failed tests alone)", check.label),
            command: alone.clone(),
            // The rerun covers no frozen test, so the first run's results still prove them.
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        };
        let first_log = flaky_log(ctx, step, &check.id, ran);
        let second = match crate::trace::command_rerun(|| rerun.run(ctx, step)) {
            Ok(second) if second.passed() => second,
            Ok(second) => {
                return Rerun::Failed(format!(
                    "The rerun of only the failed tests, alone (`{alone}`), failed too, so this is a real failure.\n{}",
                    shown_output(ctx, step, &rerun, &second)
                ));
            }
            Err(error) => {
                return Rerun::Failed(format!(
                    "The rerun of only the failed tests, alone (`{alone}`), did not run, so this counts as a real failure: {error}"
                ));
            }
        };
        let (command, rerun_log, whole_ran) = if found.fail_fast {
            let (results, ask) = match &check.source {
                CheckSource::Test { results, ask } => (results.clone(), ask.clone()),
                _ => (None, None),
            };
            // The whole run writes the results that prove the frozen tests afresh.
            if let Some(path) = &results
                && let Err(error) = std::fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Rerun::Failed(format!(
                    "The failed tests passed alone (`{alone}`), but ADLC cannot remove the first run's test results file: {error}. This counts as a real failure."
                ));
            }
            // Fewer test threads give a test that fails only under load fewer tests beside it.
            let whole = CheckCommand {
                id: format!("{}-full", check.id),
                label: format!(
                    "{} (whole command with fewer test threads after the failed tests passed alone)",
                    check.label
                ),
                command: crate::test_targets::cargo_fewer_threads(
                    &check.command,
                    crate::test_targets::fewer_test_threads(),
                ),
                source: CheckSource::Test { results, ask },
            };
            match crate::trace::command_rerun(|| whole.run(ctx, step)) {
                Ok(third) if third.passed() => {
                    let log = flaky_log(ctx, step, &whole.id, &third);
                    (
                        format!("{alone} && {}", whole.command),
                        log,
                        Some((whole.id, third)),
                    )
                }
                Ok(third) => {
                    return Rerun::Failed(format!(
                        "The failed tests passed alone (`{alone}`), but the whole test command failed when it ran once more, so this is a real failure.\n{}",
                        shown_output(ctx, step, &whole, &third)
                    ));
                }
                Err(error) => {
                    return Rerun::Failed(format!(
                        "The failed tests passed alone (`{alone}`), but the whole test command did not run once more, so this counts as a real failure: {error}"
                    ));
                }
            }
        } else {
            (alone, flaky_log(ctx, step, &rerun.id, &second), None)
        };
        let mut failed: Vec<String> = found.tests.into_iter().map(|test| test.name).collect();
        failed.sort();
        failed.dedup();
        Rerun::Passed(Box::new((
            adlc_evidence::FlakyRerun {
                command: check.command.clone(),
                exit,
                failed,
                rerun: command,
                first_log,
                rerun_log,
            },
            whole_ran,
        )))
    }
}

/// The end of the log of command `id`, or of `ran`'s tail when the log cannot be read, for
/// a flaky-pass record.
fn flaky_log(ctx: &Ctx, step: &str, id: &str, ran: &command::Ran) -> String {
    std::fs::read(log_path(ctx, step, id)).map_or_else(
        |_| adlc_evidence::flaky_log(ran.tail.as_bytes()),
        |bytes| adlc_evidence::flaky_log(&bytes),
    )
}

/// The kind of the result of the Done-when check `command`, from its output log.
fn check_kind(
    ctx: &Ctx,
    step: &str,
    id: &str,
    command: &str,
    ran: &command::Ran,
) -> crate::done_when::CheckKind {
    let log = std::fs::read(log_path(ctx, step, id))
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES);
    let complete = matches!(ran.exit, Exit::Code(_))
        && !ran.late_output
        && ran.stderr.is_some()
        && log.is_some();
    let output = log.map_or_else(String::new, |bytes| {
        String::from_utf8_lossy(&bytes).into_owned()
    });
    crate::done_when::classify(command, ran.exit, &output, complete)
}

/// The whole output of a check from its log, or its tail when the log is missing or cut at
/// its size limit.
fn full_output(ctx: &Ctx, step: &str, check: &CheckCommand, ran: &command::Ran) -> String {
    output_of(ctx, step, &check.id, ran)
}

/// The whole output of command `id` from its log, or its tail when the log is missing or
/// cut at its size limit.
fn output_of(ctx: &Ctx, step: &str, id: &str, ran: &command::Ran) -> String {
    std::fs::read(log_path(ctx, step, id))
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
        .map_or_else(
            || ran.tail.clone(),
            |bytes| String::from_utf8_lossy(&bytes).into_owned(),
        )
}

/// The saved log of command `id`, with the kept end of a long test output, for the
/// failed-test record (contract §6, "The failed tests of a step"). Its tail when the log is
/// missing.
fn saved_output(ctx: &Ctx, step: &str, id: &str, ran: &command::Ran) -> String {
    std::fs::read(log_path(ctx, step, id)).map_or_else(
        |_| ran.tail.clone(),
        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// Whether one of the Rust `files` defines a function named `function`. A file that exists
/// but cannot be read counts as defining it.
fn defines_function(top: &Path, files: &[String], function: &str) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let needle = format!("fn {function}");
    files
        .iter()
        .filter(|file| file.ends_with(".rs"))
        .any(|file| match std::fs::read(top.join(file)) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                text.match_indices(&needle).any(|(at, _)| {
                    let before = at.checked_sub(1).map(|i| text.as_bytes()[i]);
                    let after = text.as_bytes().get(at + needle.len()).copied();
                    !before.is_some_and(word) && !after.is_some_and(word)
                })
            }
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        })
}

/// Runs one batched group of Appendix checks and returns each member's result under its
/// check number. An empty map means fall back to the single commands.
fn run_check_batch(
    ctx: &Ctx,
    step: &str,
    group: &crate::check_batch::Group,
) -> Result<BTreeMap<usize, Result<command::Ran, PackError>>, PackError> {
    let Some(first) = group.members.first() else {
        return Ok(BTreeMap::new());
    };
    let id = format!("check-batch-{}", first.number);
    let limits = limits(ctx, step, &id)?;
    let folder = crate::test_results::Folder::create()?;
    let results = folder.file(&id);
    let ran = match run_test(
        ctx,
        &group.command,
        &limits,
        Some(&results),
        Some(&group.ask),
    ) {
        Ok(ran) => ran,
        Err(error) => {
            return Ok(group
                .members
                .iter()
                .map(|member| (member.number, Err(error.clone())))
                .collect());
        }
    };
    let text = std::fs::read_to_string(&results).ok();
    let Some(outcomes) = crate::check_batch::decide(group, ran.exit, text.as_deref(), &ran.tail)
    else {
        return Ok(BTreeMap::new());
    };
    let group_log = limits
        .log
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut results_by_check = BTreeMap::new();
    for outcome in outcomes {
        let member = group
            .members
            .iter()
            .find(|member| member.number == outcome.number);
        let command = member.map_or("", |member| member.command.as_str());
        let selector = member.map_or("", |member| member.selector.as_str());
        let log = log_path(ctx, step, &format!("check-{}", outcome.number));
        if let Some(parent) = log.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let summary = format!(
            "Check {}\nCommand: {}\nSelector: {}\nBatched command: {}\nOutcome: {}\nMatched tests: {}\nFailed tests: {}\nFull batch log: {}\n",
            outcome.number,
            command,
            selector,
            group.command,
            if outcome.passed { "passed" } else { "failed" },
            outcome.matched.join(", "),
            outcome.failed.join(", "),
            group_log
        );
        let _ = std::fs::write(&log, summary.as_bytes());
        let exit = if outcome.passed {
            Exit::Code(0)
        } else {
            match ran.exit {
                Exit::TimedOut => Exit::TimedOut,
                Exit::Signal => Exit::Signal,
                Exit::Code(_) => Exit::Code(1),
            }
        };
        let tail = if outcome.passed {
            format!(
                "Check {} passed in the batched command `{}`. Matched tests: {}.",
                outcome.number,
                group.command,
                outcome.matched.join(", ")
            )
        } else {
            format!(
                "Check {} failed in the batched command `{}`: {}\n{}",
                outcome.number,
                group.command,
                outcome.why,
                ran.tail.trim()
            )
        };
        results_by_check.insert(
            outcome.number,
            Ok(command::Ran {
                exit,
                tail,
                took: ran.took,
                stderr: Some(summary),
                late_output: ran.late_output,
            }),
        );
    }
    Ok(results_by_check)
}

#[allow(clippy::too_many_arguments)]
fn run_checks_with(
    ctx: &Ctx,
    step: &str,
    checks: Vec<CheckCommand>,
    mut reruns: Option<&mut Reruns>,
    selected_tree: Option<&str>,
    mut selected_counts: Option<&mut Vec<crate::related_results::Count>>,
    mut verify: Option<&mut VerifyBase>,
    mut passed_runs: Option<&mut Vec<CheckResultRun>>,
    batches: Option<&crate::check_batch::Batches>,
    mut passed_static: Option<&mut Vec<crate::static_overlap::PassInput>>,
    mut reused_tests: Option<&mut Vec<crate::test_overlap::ReusedResult>>,
    before_snapshot: Option<&serde_json::Value>,
    mut pending_records: Option<&mut Vec<crate::test_overlap::PendingRecord>>,
) -> Result<(), PackError> {
    let test_commands: Vec<String> = checks
        .iter()
        .filter(|check| matches!(check.source, CheckSource::Test { .. }))
        .map(|check| check.command.clone())
        .collect();
    let single_test = before_snapshot.is_some() && test_commands.len() <= 1;
    let settled = if selected_tree.is_none() && !test_commands.is_empty() {
        match before_snapshot {
            Some(snapshot) => crate::test_overlap::settle_with(ctx, step, &test_commands, snapshot),
            None => crate::test_overlap::settle(ctx, step, &test_commands),
        }
    } else {
        crate::test_overlap::Settled::default()
    };
    let record_tests = !matches!(step, "review" | "second-opinion")
        || config::ci_checks(ctx.top, config::At::Run(ctx.run_dir))
            .ok()
            .flatten()
            .is_some();
    // The shared run-base failure rule's decision for each failed command that the verifier
    // sorted (contract §6, "Tests that fail the same way on the run base").
    let mut decisions: Vec<crate::base_failures::Rule> = Vec::new();
    let mut known_seen = false;
    let mut failures = Vec::new();
    let mut setup_error: Option<PackError> = None;
    // Whether a test outside the run's change failed.
    let mut outside = false;
    // The files under `tests/` that kept the pack from sorting a failed test command's tests.
    let mut unclassified: Vec<String> = Vec::new();
    // The failed test targets and the command that reruns only them, per test command.
    let mut targeted = Vec::new();
    // Whether a done-when check failed. The test commands after it then do not start.
    let mut check_failed = false;
    let mut skipped = Vec::new();
    // Test commands that ADLC stopped at their time limit before any test failed.
    let mut timed_out = Vec::new();
    // Whether a command failed in a way that the change can cause and the builder can fix.
    let mut real_failure = false;
    // The result of each done-when check, for a refusal at the time limit.
    let mut check_results = Vec::new();
    // Done-when checks whose command exited 0 but ran no test.
    let mut vacuous_checks: Vec<(usize, String)> = Vec::new();
    // The failed tests that failed at `test-first` too, and whether every failed command
    // failed only in such tests (contract §6, "Tests that failed before the change").
    let mut before_change: Vec<String> = Vec::new();
    let mut only_before = true;
    // The static checks that failed the same way on the run base, and whether every failed
    // command did (contract §6, "Static checks that failed on the base").
    let mut on_base: Vec<String> = Vec::new();
    let mut only_on_base = step == "static-checks";
    let mut base_tree = None;
    let mut test_index = 0usize;
    let mut ran_command = false;
    // The test commands that failed, with their failed tests and the end of their output
    // (contract §6, "The failed tests of a step").
    let mut failed_tests: Vec<crate::failed_tests::Failed> = Vec::new();
    // Whether a done-when check failed because its program is in a package folder only.
    let mut tool_in_package = false;
    // The programs and modules that the machine lacks, from the failed checks.
    let mut missing_tools = false;
    // Batched Appendix checks that already ran, and each member's result.
    let mut batch_done: BTreeSet<usize> = BTreeSet::new();
    let mut batch_results: BTreeMap<usize, Result<command::Ran, PackError>> = BTreeMap::new();
    for check in checks {
        let index = if matches!(check.source, CheckSource::Test { .. }) {
            let index = test_index;
            test_index += 1;
            Some(index)
        } else {
            None
        };
        if let Some(tree) = selected_tree {
            check_selected_tree(ctx, tree)?;
        }
        let CheckCommand { label, command, .. } = &check;
        let appendix = matches!(check.source, CheckSource::Appendix);
        if check_failed && matches!(check.source, CheckSource::Test { .. }) {
            // The trace shows the command as not run.
            if let Ok(limits) = limits(ctx, step, &check.id) {
                crate::trace::command(&limits, Duration::ZERO, None);
            }
            skipped.push(format!("`{command}`"));
            continue;
        }
        if selected_tree.is_some() && matches!(check.source, CheckSource::Test { .. }) {
            validate_selected_program(ctx, command).map_err(|mut error| {
                // The plan passed preflight. A later change after a check ran is a check
                // failure, not a bad agent selection. Under `"auto"`, ADLC made the
                // plan itself, so no such failure asks an agent either.
                let core_made = matches!(
                    crate::config::test_selection(ctx.top, crate::config::At::Run(ctx.run_dir)),
                    Ok(crate::config::TestSelection::Auto)
                );
                if (ran_command || core_made)
                    && error.kind == crate::ErrorKind::Refusal("related-tests-invalid")
                {
                    error.kind = crate::ErrorKind::Other;
                }
                error
            })?;
        }
        // Build keeps the time and the passed tests of each plain test command, which
        // mutation may use as its classic baseline.
        let keep = reruns.is_some()
            && matches!(
                check.source,
                CheckSource::Test {
                    results: None,
                    ask: None
                }
            );
        let check_number = check
            .id
            .strip_prefix("check-")
            .and_then(|number| number.parse::<usize>().ok());
        let batch = batches.and_then(|batches| {
            check_number.and_then(|number| {
                batches
                    .member
                    .get(&number)
                    .map(|&index| (index, &batches.groups[index]))
            })
        });
        let reused_test = if batch.is_some() || selected_tree.is_some() {
            None
        } else {
            settled.reused(command)
        };
        if let Some((group_index, group)) = batch
            && !batch_done.contains(&group_index)
        {
            batch_done.insert(group_index);
            for (number, result) in run_check_batch(ctx, step, group)? {
                batch_results.insert(number, result);
            }
        }
        let batch_result = batch
            .and(check_number)
            .and_then(|number| batch_results.remove(&number));
        if matches!(check.source, CheckSource::Test { .. })
            && reused_test.is_none()
            && batch_result.is_none()
        {
            let remaining = ctx
                .deadline
                .saturating_duration_since(adlc_base::clock::now());
            if let Some(error) =
                crate::test_command_guard::before_command(ctx, &settled, command, remaining)
            {
                return Err(error);
            }
        }
        let before_test = if matches!(check.source, CheckSource::Test { .. })
            && reused_test.is_none()
            && batch_result.is_none()
        {
            if single_test {
                before_snapshot.cloned()
            } else {
                changes::snapshot(ctx.top, ctx.run_dir).ok()
            }
        } else {
            None
        };
        let command_available = ctx
            .deadline
            .saturating_duration_since(adlc_base::clock::now());
        let started = adlc_base::clock::now();
        let (result, watched) = if let Some(batch_result) = batch_result {
            match batch_result {
                Ok(ran) => (Ok(ran), None),
                Err(error) => (Err(error), None),
            }
        } else if let Some(entry) = reused_test {
            if let Ok(limits) = limits(ctx, step, &check.id) {
                crate::trace::command(&limits, Duration::ZERO, Some(Exit::Code(0)));
            }
            if let Some(out) = passed_runs.as_deref_mut() {
                out.push(CheckResultRun {
                    id: check.id.clone(),
                    command: command.clone(),
                    cwd: ".".into(),
                    tests: Vec::new(),
                });
            }
            if let Some(out) = reused_tests.as_deref_mut() {
                out.push(entry.clone());
            }
            (
                Ok(command::Ran {
                    exit: Exit::Code(0),
                    tail: format!(
                        "Kept the passing result of `{command}` from tree `{}` in step `{}`.",
                        entry.tree, entry.from
                    ),
                    took: Duration::ZERO,
                    stderr: Some(String::new()),
                    late_output: false,
                }),
                None,
            )
        } else if keep {
            check.run_watched(ctx, step)
        } else {
            (check.run(ctx, step), None)
        };
        ran_command = true;
        let took = adlc_base::clock::since(started);
        if let (Some(counts), Some(index), Ok(ran)) =
            (selected_counts.as_deref_mut(), index, &result)
            && let Some(count) = counts.get_mut(index)
        {
            let log = std::fs::read(log_path(ctx, step, &check.id))
                .ok()
                .filter(|bytes| bytes.len() < command::LOG_BYTES);
            let complete = matches!(ran.exit, Exit::Code(_))
                && !ran.late_output
                && ran.stderr.is_some()
                && log.is_some();
            let output = log
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            *count = crate::related_results::classify(
                selected_runner(&check.command),
                &output,
                complete,
            );
        }
        // A missing program is a setup error: every command still runs.
        if appendix
            && match &result {
                Ok(ran) => !ran.passed(),
                Err(e) => {
                    e.kind != crate::ErrorKind::Setup && e.cause != Some("program-unavailable")
                }
            }
        {
            check_failed = true;
        }
        match result {
            Ok(ran) if ran.passed() => {
                if appendix {
                    let kind = check_kind(ctx, step, &check.id, command, &ran);
                    if kind == crate::done_when::CheckKind::PassesVacuous {
                        let number = check_number.unwrap_or_default();
                        failures.push(crate::done_when::vacuous_message(number, command));
                        check_results.push(format!("{label} (`{command}`) ran no test."));
                        vacuous_checks.push((number, command.clone()));
                        check_failed = true;
                        crate::trace::cause(crate::done_when::CHECK_RAN_NO_TEST_CAUSE);
                        continue;
                    }
                    check_results.push(format!("{label} (`{command}`) passed."));
                }
                if reused_test.is_none()
                    && let Some(records) = passed_static.as_deref_mut()
                    && let Some(key) = check_command_key(&check)
                    && let Some(files) = match &check.source {
                        CheckSource::Static { files, .. } | CheckSource::Repository { files } => {
                            Some(command_files(command, files))
                        }
                        _ => None,
                    }
                {
                    records.push(crate::static_overlap::PassInput {
                        check: key,
                        id: check.id.clone(),
                        command: command.clone(),
                        files,
                        ms: u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                    });
                }
                if reused_test.is_none()
                    && let Some(out) = passed_runs.as_deref_mut()
                {
                    let tests = match &watched {
                        Some((watched, Some(_)))
                            if !watched.failed && !watched.passed.is_empty() =>
                        {
                            watched.passed.iter().cloned().collect()
                        }
                        _ => Vec::new(),
                    };
                    out.push(CheckResultRun {
                        id: check.id.clone(),
                        command: command.clone(),
                        cwd: ".".into(),
                        tests,
                    });
                }
                if reused_test.is_none()
                    && record_tests
                    && matches!(check.source, CheckSource::Test { .. })
                {
                    let ms = u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX);
                    if single_test && let Some(pending) = pending_records.as_deref_mut() {
                        pending.push(crate::test_overlap::PendingRecord {
                            command: command.clone(),
                            id: check.id.clone(),
                            ms,
                        });
                    } else if let Some(before) = before_test.as_ref() {
                        crate::test_overlap::record(ctx, step, command, &check.id, ms, before);
                    }
                }
                if let (Some(reruns), Some((watched, stop))) = (reruns.as_deref_mut(), watched) {
                    // As the mutation baseline keeps them: a run that named a failed test or
                    // no passed test gives no names.
                    let passed = (stop.is_some() && !watched.failed && !watched.passed.is_empty())
                        .then(|| watched.passed.into_iter().collect());
                    reruns.baselines.push(crate::mutation::build_baseline::Run {
                        command: command.clone(),
                        took: Duration::from_millis(
                            u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                        ),
                        passed,
                        stop,
                    });
                }
            }
            Ok(ran) => {
                if matches!(check.source, CheckSource::Test { .. }) && ran.exit == Exit::TimedOut {
                    crate::test_overlap::record_timeout(
                        ctx,
                        step,
                        command,
                        &check.id,
                        u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                        step_budget(ctx.top, ctx.run_dir),
                        command_available,
                    );
                }
                let rerun = reruns.as_deref().map_or(Rerun::None, |reruns| {
                    reruns.attempt(ctx, step, &check, &ran)
                });
                let rerun = match rerun {
                    Rerun::Passed(passed) => {
                        let (flaky, whole_ran) = *passed;
                        if let (Some(counts), Some(index), Some((whole_id, third))) =
                            (selected_counts.as_deref_mut(), index, whole_ran)
                            && let Some(count) = counts.get_mut(index)
                        {
                            let log = std::fs::read(log_path(ctx, step, &whole_id))
                                .ok()
                                .filter(|bytes| bytes.len() < command::LOG_BYTES);
                            let complete = matches!(third.exit, Exit::Code(_))
                                && !third.late_output
                                && third.stderr.is_some()
                                && log.is_some();
                            let output = log
                                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                                .unwrap_or_default();
                            *count = crate::related_results::classify(
                                selected_runner(&check.command),
                                &output,
                                complete,
                            );
                        }
                        if let Some(reruns) = reruns.as_deref_mut() {
                            reruns.flaky.push(flaky);
                        }
                        continue;
                    }
                    Rerun::Failed(message) => Some(message),
                    Rerun::None => None,
                };
                let (untouched, named) = reruns
                    .as_deref_mut()
                    .map(|reruns| reruns.note_failure(ctx, step, &check, &ran))
                    .unwrap_or_default();
                if let Some(reruns) = reruns.as_deref() {
                    for path in &reruns.failed.unclassified {
                        if !unclassified.contains(path) {
                            unclassified.push(path.clone());
                        }
                    }
                }
                match reruns
                    .as_deref()
                    .filter(|_| step == "build")
                    .and_then(|reruns| reruns.failed_before(ctx, step, &check, &ran))
                {
                    Some(names) => {
                        for name in names {
                            if !before_change.contains(&name) {
                                before_change.push(name);
                            }
                        }
                    }
                    None => only_before = false,
                }
                // A test command stopped at its time limit is no fault of the change
                // unless a test failed before the stop (contract §6, "`build`: a test
                // command stopped at its time limit").
                let stopped = (step == "build"
                    && matches!(check.source, CheckSource::Test { .. })
                    && ran.exit == Exit::TimedOut)
                    .then(|| {
                        crate::test_targets::CargoProgress::of(&full_output(
                            ctx, step, &check, &ran,
                        ))
                    })
                    .filter(|progress| !progress.failed);
                if let Some(progress) = stopped {
                    let cargo = command.split_whitespace().next().is_some_and(|program| {
                        Path::new(program)
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            == Some("cargo")
                    });
                    timed_out.push((
                        label.clone(),
                        command.clone(),
                        ran.took,
                        cargo.then_some(progress),
                    ));
                } else {
                    real_failure = true;
                    crate::trace::cause(if matches!(&check.source, CheckSource::Test { .. }) {
                        "test-failed"
                    } else if matches!(step, "static-checks" | "mutation-static-checks") {
                        "static-check-failed"
                    } else {
                        "check-failed"
                    });
                }
                let exit = match ran.exit {
                    Exit::Code(code) => format!("exit code {code}"),
                    Exit::Signal => "a signal".into(),
                    Exit::TimedOut => "a timeout".into(),
                };
                if appendix {
                    check_results.push(format!("{label} (`{command}`) failed with {exit}."));
                }
                if matches!(check.source, CheckSource::Test { .. })
                    && matches!(ran.exit, Exit::Code(_))
                    && let Some(rerun) = crate::test_targets::cargo_failed_rerun(
                        &check.command,
                        ran.stderr.as_deref(),
                        &ran.tail,
                    )
                {
                    targeted.push(rerun);
                }
                if matches!(check.source, CheckSource::Test { .. }) && ran.exit != Exit::TimedOut {
                    failed_tests.push(crate::failed_tests::Failed::of(
                        command,
                        &exit,
                        &saved_output(ctx, step, &check.id, &ran),
                    ));
                }
                let mut failure = format!(
                    "{label} (`{command}`) failed with {exit}.\n{}",
                    shown_output(ctx, step, &check, &ran)
                );
                if let Some(tool) = crate::check_tool::missing_on_machine(ctx.top, &ran.tail)
                    .or_else(|| {
                        ran.stderr.as_deref().and_then(|stderr| {
                            crate::check_tool::missing_on_machine(ctx.top, stderr)
                        })
                    })
                {
                    let hint = appendix
                        .then(|| crate::check_tool::hint(ctx.top, command, &tool))
                        .flatten();
                    failure.push('\n');
                    if let Some(hint) = hint {
                        failure.push_str(&hint);
                        tool_in_package = true;
                    } else {
                        failure.push_str(&crate::check_tool::missing_line(&tool));
                        missing_tools = true;
                    }
                }
                if let Some(rerun) = rerun {
                    failure.push('\n');
                    failure.push_str(&rerun);
                }
                if selected_tree.is_some()
                    && matches!(check.source, CheckSource::Test { .. })
                    && selected_runner(command) == crate::related_results::Runner::Other
                {
                    failure.push_str(&format!("\n{}", unverified_text(command)));
                }
                if !untouched.is_empty() {
                    failure.push_str(&format!(
                        "\nThe failed test targets {} are tests that this run did not write or change.",
                        backticked(&untouched)
                    ));
                    outside = true;
                }
                if !named.is_empty() {
                    failure.push_str(&format!(
                        "\nThe failed tests {} are tests that this run did not write or change.",
                        backticked(&named)
                    ));
                    outside = true;
                }
                if !unclassified.is_empty() && matches!(check.source, CheckSource::Test { .. }) {
                    failure.push('\n');
                    failure.push_str(&unclassified_text(&unclassified));
                }
                failures.push(failure);
                if let Some(verify) = verify.as_deref_mut() {
                    let own = reruns.as_deref().or(verify.own.as_ref());
                    let log = std::fs::read(log_path(ctx, step, &check.id))
                        .ok()
                        .filter(|bytes| bytes.len() < command::LOG_BYTES)
                        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
                    let can_verify =
                        matches!(check.source, CheckSource::Test { .. }) && own.is_some();
                    if can_verify {
                        let outcome = verify.verifier.verify(
                            ctx,
                            step,
                            &check.id,
                            command,
                            &ran,
                            log.as_deref(),
                            &|test| {
                                own.is_some_and(|own| {
                                    own.outside(
                                        ctx,
                                        &crate::test_targets::FailedTest {
                                            target: test.target.clone(),
                                            name: test.name.clone(),
                                        },
                                    )
                                })
                            },
                        );
                        decisions.push(outcome.rule());
                        known_seen |= outcome.seen_on_base;
                        if let Some(note) = outcome.note
                            && let Some(failure) = failures.last_mut()
                        {
                            failure.push('\n');
                            failure.push_str(&note);
                        }
                    } else {
                        decisions.push(crate::base_failures::Rule::Refuse);
                        verify.verifier.record_no_verdict(
                            command,
                            "the failed command could not be verified on the run base",
                        );
                    }
                }
                if only_on_base && failed_on_base(ctx, step, &check, &ran, &mut base_tree) {
                    on_base.push(label.clone());
                } else {
                    only_on_base = false;
                }
            }
            Err(mut e) if e.kind == crate::ErrorKind::Setup => {
                if matches!(step, "review" | "second-opinion") {
                    e.message = format!("`{command}`: {}", e.message);
                }
                if let Some(first) = setup_error.as_mut() {
                    first.message.push_str(&format!("\n{}", e.message));
                    if !first.next.contains(&e.next) {
                        first.next.push_str(&format!("\n{}", e.next));
                    }
                } else {
                    setup_error = Some(e);
                }
            }
            Err(e) => {
                only_before = false;
                only_on_base = false;
                if verify.is_some() {
                    decisions.push(crate::base_failures::Rule::Refuse);
                }
                if let Some(cause) = e.cause {
                    crate::trace::cause(cause);
                }
                if e.cause == Some("budget-exhausted") {
                    if appendix {
                        check_results.push(format!(
                            "{label} (`{command}`) did not run, because no time was left."
                        ));
                    }
                } else {
                    real_failure = true;
                    if appendix {
                        check_results.push(format!("{label} (`{command}`) could not run."));
                    }
                }
                let mut failure = format!("{label} (`{command}`): {e}");
                if e.cause == Some("program-unavailable")
                    && let Some(tool) = command
                        .split_whitespace()
                        .find(|word| !word.contains('='))
                        .filter(|word| !word.contains(['/', '\\']))
                {
                    let hint = appendix
                        .then(|| crate::check_tool::hint(ctx.top, command, tool))
                        .flatten();
                    failure.push('\n');
                    if let Some(hint) = hint {
                        failure.push_str(&hint);
                        tool_in_package = true;
                    } else {
                        failure.push_str(&crate::check_tool::missing_line(tool));
                        missing_tools = true;
                    }
                }
                failures.push(failure);
            }
        }
    }
    if !skipped.is_empty() {
        failures.push(format!(
            "ADLC did not run the test {} {}, because a done-when check failed. The test commands run once every check passes.",
            if skipped.len() == 1 { "command" } else { "commands" },
            skipped.join(", ")
        ));
    }
    let mut base_failure = false;
    if !failed_tests.is_empty() {
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .ok()
            .map(|subject| subject.git_tree);
        crate::failed_tests::save(ctx.run_dir, step, tree.as_deref(), &failed_tests);
        let head_failures = crate::head_failures::names_in(ctx.run_dir);
        let mut failed_head: Vec<String> = Vec::new();
        for name in failed_tests.iter().flat_map(|failed| failed.tests.iter()) {
            if head_failures.contains(name) && !failed_head.contains(name) {
                failed_head.push(name.clone());
            }
        }
        if !failed_head.is_empty() {
            failures.push(format!(
                "The failed tests {} are head failures of the commits. Make each head failure pass. Change the code of the commits, or change a test of the commits only when that test is wrong.",
                backticked(&failed_head)
            ));
        }
        let names: Vec<String> = failed_tests
            .iter()
            .flat_map(|failed| failed.tests.iter().cloned())
            .collect();
        base_failure = crate::test_failure::before_change(ctx.run_dir)
            .is_some_and(|before| names.iter().any(|name| before.names().contains(name)));
        failures.push(crate::failed_tests::refusal_text(
            ctx.run_dir,
            &failed_tests,
        ));
    }
    if !timed_out.is_empty() && !failures.is_empty() {
        if real_failure {
            crate::trace::cause("test-failed");
        } else {
            crate::trace::cause(TIMED_OUT_CAUSE);
            let mut facts = Vec::new();
            for (label, command, took, progress) in timed_out {
                facts.push(format!(
                    "{label} (`{command}`) ran for {} s, and ADLC stopped it at the step time limit.",
                    took.as_secs()
                ));
                if let Some(progress) = progress {
                    facts.push(progress.text());
                }
                if let Some(note) = crate::load_wait::timeout_note(ctx.run_dir, &command) {
                    facts.push(note);
                }
            }
            facts.extend(check_results);
            facts.push(TIMED_OUT_CAUSE_TEXT.into());
            failures.push(facts.join("\n"));
            let mut message = failures.join("\n");
            let mut next = TIMED_OUT_NEXT.to_owned();
            if let Some(setup) = setup_error {
                message.push('\n');
                message.push_str(&setup.message);
                next.push('\n');
                next.push_str(&setup.next);
            }
            return Err(PackError::new(message, next).with_cause(TIMED_OUT_CAUSE));
        }
    }
    let verified = verify
        .as_deref()
        .map_or(0, |verify| verify.verifier.verified());
    let passes_on_base = verify.as_deref().is_some_and(|verify| {
        verify.verifier.verdict() == crate::base_failures::BaseVerdict::PassesOnBase
    });
    // One shared decision for every failed test command that a step runs. When the rule
    // lets the check go on, the caller records the failure and the run continues.
    let decision = if !failures.is_empty()
        && timed_out.is_empty()
        && skipped.is_empty()
        && setup_error.is_none()
        && verify.is_some()
    {
        crate::base_failures::decide(&decisions, known_seen)
    } else {
        crate::base_failures::Rule::Refuse
    };
    if decision.continues() {
        match decision {
            crate::base_failures::Rule::SameOnBase if verified > 0 => {
                failures.push(format!(
                    "Each failed test also fails the same way on the run base, before the change: ADLC ran the same {} there, and the same tests failed with the same failure lines.",
                    if verified == 1 { "command" } else { "commands" }
                ));
            }
            crate::base_failures::Rule::KnownOnBase => {
                failures.push(
                    "Each failed test is a known base failure: ADLC saw it fail on the run base earlier in this run. The base check did not fail them the same way this time.".into(),
                );
            }
            _ => {}
        }
        let cause = verify
            .as_deref()
            .map_or(crate::base_failures::BUILD_CAUSE, |verify| verify.cause);
        return Err(PackError::new(failures.join("\n"), ON_BASE_NEXT).with_cause(cause));
    }
    if failures.is_empty() {
        setup_error.map_or(Ok(()), Err)
    } else if only_before
        && !before_change.is_empty()
        && timed_out.is_empty()
        && skipped.is_empty()
        && setup_error.is_none()
    {
        // The builder cannot fix a test that failed before the change, so ADLC asks
        // the owner at once and spends no try. The check still fails.
        crate::trace::cause(BEFORE_CHANGE_CAUSE);
        failures.push(format!(
            "The failed tests {} also failed at test-first, before the change. They are not tests of test-first, and the run did not change them.",
            backticked(&before_change)
        ));
        Err(PackError::new(failures.join("\n"), BEFORE_CHANGE_NEXT).with_cause(BEFORE_CHANGE_CAUSE))
    } else if only_on_base
        && on_base.len() == failures.len()
        && timed_out.is_empty()
        && skipped.is_empty()
        && setup_error.is_none()
    {
        // The builder cannot fix a check that fails the same way without the change, so
        // the owner decides at once and no try is spent. The check still fails.
        failures.push(format!(
            "{} also {} on the run base, before the change, with the same failure lines. The change did not cause {}.",
            on_base.join(", "),
            if on_base.len() == 1 { "fails" } else { "fail" },
            if on_base.len() == 1 { "this failure" } else { "these failures" },
        ));
        Err(PackError::new(failures.join("\n"), STATIC_BASE_NEXT).with_cause(STATIC_BASE_CAUSE))
    } else {
        let mut next = if step == "static-checks" {
            STATIC_CHECKS_NEXT
        } else {
            "Dispatch the builder to fix every failed check, then call done. ADLC runs every check itself."
        }.to_owned();
        for (targets, rerun) in targeted {
            next.push_str(&format!(
                " To reproduce the failure quickly, rerun only the failed test targets {} with `{rerun}`. `done` still runs the whole test command.",
                backticked(&targets)
            ));
        }
        if outside && unclassified.is_empty() {
            if passes_on_base {
                failures.push(format!(
                    "\nThe base verdict is `passes-on-base`: {}",
                    base_verdict_sentence(&crate::base_failures::BaseVerdict::PassesOnBase)
                ));
                next.push_str(PASSES_ON_BASE_NEXT);
            } else {
                next.push_str(UNTOUCHED_NEXT);
            }
        }
        if base_failure {
            next.push_str(crate::failed_tests::BASE_FAILURE_NEXT);
        }
        if !unclassified.is_empty() {
            next.push_str(UNCLASSIFIED_NEXT);
        }
        if tool_in_package {
            next.push_str(crate::check_tool::NEXT);
        }
        if missing_tools {
            next.push_str(crate::check_tool::MISSING_NEXT);
        }
        if !vacuous_checks.is_empty() {
            next = vacuous_checks
                .iter()
                .map(|(number, command)| crate::done_when::vacuous_next(*number, command))
                .collect::<Vec<_>>()
                .join(" ");
            if failures.len() > vacuous_checks.len() {
                next.push_str(
                    " Dispatch the builder to fix every other failed check, then call done.",
                );
            }
        }
        if let Some(setup) = setup_error {
            failures.push(setup.message);
            next.push('\n');
            next.push_str(&setup.next);
        }
        if step == "build" {
            ensure_fix_all(&mut next);
        }
        Err(PackError::new(failures.join("\n"), next))
    }
}
/// The trace cause of a `build` refusal whose only failure is a test command that ADLC
/// stopped at its time limit (contract §6, "`build`: a test command stopped at its time
/// limit"), and of a `test-first` refusal whose test command ADLC stopped at that limit.
/// ADLC then asks the owner at once and adds no try.
pub const TIMED_OUT_CAUSE: &str = "test-command-timed-out";
const TIMED_OUT_CAUSE_TEXT: &str = "No test failed. The likely cause is load on the machine, or a test suite that needs more time than the step time limit. The change has nothing to fix for this.";
/// The fact that ends a `test-first` refusal whose test command ADLC stopped at its
/// time limit.
const TEST_FIRST_TIMED_OUT_TEXT: &str = "A test command that ADLC stops at its time limit proves no failing test. The likely cause is high load on the machine. Or the test suite needs more time than the step time limit.";
const TEST_FIRST_TIMED_OUT_NEXT: &str = "Do not change the tests or the test command for this. ADLC stopped the command at its time limit. The owner decides if it runs again.";
const TIMED_OUT_NEXT: &str = "Do not change code for this: no test failed. Lower the load on the machine, or narrow the test command with test.scopes in .adlc/config.json on the base branch, then run the build checks again.";

/// The next action of a `static-checks` refusal that the builder can fix.
const STATIC_CHECKS_NEXT: &str = "Dispatch the builder to fix every failed check. Fix every failure listed in this refusal, tests and static checks, before the next done. For missing tools, install them as the pack's README (packs/<id>/README.md in the adlc repository) says, or replace the command under staticChecks in .adlc/config.json before restarting the run. Then call done.";

/// A failure that the builder can fix joined a refusal of checks that fail on the run base,
/// so the builder fixes it first and no owner is asked.
fn not_only_on_base(error: &mut PackError) {
    if error.cause == Some(STATIC_BASE_CAUSE) {
        error.cause = None;
        error.next = STATIC_CHECKS_NEXT.into();
    }
}

/// The trace cause of a `static-checks` refusal whose only failures are static checks that
/// fail the same way on the run base (contract §6, "Static checks that failed on the
/// base"). ADLC then asks the owner at once and adds no try.
pub const STATIC_BASE_CAUSE: &str = "static-check-failed-on-base";
const STATIC_BASE_NEXT: &str = "Do not change code for this: the change did not cause these failures. Fix them on the base branch in a separate pull request, or fix this machine or its setup when that is the cause. No answer skips a check: static-checks passes only when every static check passes.";

/// Whether a static check that failed at `static-checks` fails the same way on the run
/// base (contract §6, "Static checks that failed on the base"). `tree` holds the export of
/// the run base, made at the first call, or `None` when the export failed.
fn failed_on_base(
    ctx: &Ctx,
    step: &str,
    check: &CheckCommand,
    ran: &command::Ran,
    tree: &mut Option<Option<crate::base_proof::BaseExport>>,
) -> bool {
    let failed = |exit: Exit| matches!(exit, Exit::Code(code) if code != 0);
    if step != "static-checks"
        || !failed(ran.exit)
        || !matches!(
            check.source,
            CheckSource::Static { .. } | CheckSource::Repository { .. }
        )
    {
        return false;
    }
    let tree = tree.get_or_insert_with(|| {
        let base = changes::base(ctx.run_dir).ok()?;
        let base = crate::base_proof::resolve_commit(ctx.top, &base).ok()?;
        let head = crate::base_proof::resolve_commit(ctx.top, "HEAD").ok()?;
        crate::base_proof::BaseExport::new(ctx.top, &base, &head, &[]).ok()
    });
    let Some(tree) = tree else {
        return false;
    };
    let path = tree.path();
    let Some((id, Ok(base_ran))) = check.run_on_base(ctx, step, &path) else {
        return false;
    };
    if !failed(base_ran.exit) {
        return false;
    }
    let roots = |dir: &Path| -> Vec<String> {
        let mut roots = vec![dir.to_string_lossy().into_owned()];
        if let Ok(real) = dir.canonicalize() {
            roots.push(real.to_string_lossy().into_owned());
        }
        roots
    };
    let (top_roots, base_roots) = (roots(ctx.top), roots(&path));
    let branch = crate::static_base::failure_lines(&full_output(ctx, step, check, ran), &top_roots);
    let base =
        crate::static_base::failure_lines(&output_of(ctx, step, &id, &base_ran), &base_roots);
    crate::static_base::same_on_base(&branch, &base)
}

/// The trace cause of a `build` refusal whose only failures are tests that failed at
/// `test-first` too and that are not the run's own (contract §6, "Tests that failed before
/// the change"). ADLC then asks the owner at once and adds no try.
pub const BEFORE_CHANGE_CAUSE: &str = "test-failed-before-change";
const BEFORE_CHANGE_NEXT: &str = "Do not change code or those tests for this. Fix the tests on the base branch in a separate pull request, or fix this machine or its setup when that is the cause. No answer skips a check: build passes only when its test command and every done-when check pass.";

/// The next action for a failure in a test that the run did not write or change
/// (contract §6, "A test outside the change fails").
const UNTOUCHED_NEXT: &str = " A failed test outside the run's change can still fail because of the change, so check that first. If the change cannot cause it, do not change or skip that test: call done with a report as `text` (`--test-report <report>` on the command line) that names the test and why. ADLC then asks the owner.";

/// The next action when the failed tests pass on the run base, so the change causes them.
const PASSES_ON_BASE_NEXT: &str = " The failed tests pass on the run base with the same git setup, so the change causes this failure. Fix the change, not the test: do not change or skip a test outside the change, then call done.";

/// The sentence of a failed test command when the run froze or changed `files`, files under
/// `tests/` that are no test target of their own (contract §6, "A test outside the change
/// fails").
pub fn unclassified_text(files: &[String]) -> String {
    format!(
        "ADLC cannot tell which failed tests are outside the change. This run wrote or changed {}, under a `tests/` folder but no test target of its own, and ADLC cannot match every failure to its test module. ADLC reruns no failed test and calls none of them outside the change.",
        backticked(files)
    )
}

/// The next action for a failed test command whose tests ADLC cannot sort (contract §6,
/// "A test outside the change fails").
pub const UNCLASSIFIED_NEXT: &str = " A report with `--test-report` cannot reach the owner while ADLC cannot tell which failed tests are the run's own. Read each failure in the log. Fix only a failure that the change causes, in the change or in a test that this run wrote or changed. Do not change a test that this run did not write or change: it is outside the approved plan. When such a test still fails, end your turn and name the test and why it fails in your turn-end report. Do not ask the owner to change their settings or machine so that tests pass.";

/// The output of a failed check for its refusal (contract §6, "`build`: the failure text").
/// A test command's output leaves out passing `test … ok` lines and says so, with the
/// path of the full log. It reads that log, so the freed room holds earlier failure
/// lines. Any other output is the tail as it is.
fn shown_output(ctx: &Ctx, step: &str, check: &CheckCommand, ran: &command::Ran) -> String {
    if !matches!(check.source, CheckSource::Test { .. }) {
        return ran.tail.clone();
    }
    let path = log_path(ctx, step, &check.id);
    let limit = Limits::default().tail_bytes;
    // A log cut at its size limit lacks the end of the output; the tail has it.
    let log = std::fs::read(&path)
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let trimmed = crate::test_targets::without_passing_tests(&ran.tail, limit);
    if trimmed.passing == 0 {
        return ran.tail.clone();
    }
    let trimmed = log
        .map(|log| crate::test_targets::without_passing_tests(&log, limit))
        .unwrap_or(trimmed);
    let shown = path
        .strip_prefix(ctx.top)
        .unwrap_or(&path)
        .display()
        .to_string()
        .replace('\\', "/");
    let cut = if trimmed.cut > 0 {
        format!(
            " and {} earlier lines over the {limit}-byte limit",
            trimmed.cut
        )
    } else {
        String::new()
    };
    format!(
        "[Left out {} passing `test … ok` lines{cut}. The full log is `{shown}`.]\n{}",
        trimmed.passing, trimmed.text
    )
}

/// `names` in backticks, joined with commas.
fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The tree-ish that a test script narrows from: the round baseline of a feedback round,
/// else the run base.
pub(crate) fn test_scope_base(ctx: &Ctx) -> Result<String, PackError> {
    match &ctx.round_base {
        Some(base) => Ok(base.clone()),
        None => Ok(changes::base(ctx.run_dir).unwrap_or_else(|_| "HEAD".into())),
    }
}

/// Write the run-folder file that names the frozen and test-first test files for a test
/// script, one repository-relative path per line. Returns its path.
pub(crate) fn write_test_scope_files(ctx: &Ctx) -> Result<PathBuf, PackError> {
    // Without a test-first or base-proof statement there are no frozen files to name. Do
    // not read the working tree snapshot for this list: a build reads it only before and
    // after its checks (contract §6, "`build`: the snapshot").
    let files = match ctx.frozen_at {
        None => Vec::new(),
        Some(_) => test_record::Record::paths_at(ctx)
            .map(|paths| {
                paths
                    .into_iter()
                    .filter(|path| ctx.top.join(path).is_file())
                    .collect()
            })
            .unwrap_or_default(),
    };
    let path = ctx.run_dir.join("test-files.txt");
    let mut text = files.join("\n");
    if !files.is_empty() {
        text.push('\n');
    }
    std::fs::write(&path, text).map_err(|e| {
        PackError::new(
            format!(
                "Cannot write the test file list in {}: {e}.",
                path.display()
            ),
            "Make the run folder writable, then call done again.",
        )
    })?;
    Ok(std::path::absolute(&path).unwrap_or(path))
}

/// Run a test command with the selection environment: `ADLC_TEST_BASE` and
/// `ADLC_TEST_FILES` (contract §11.1, "Broad tests in CI").
pub(crate) fn run_scoped_test(
    ctx: &Ctx,
    command: &str,
    limits: &Limits,
) -> Result<command::Ran, PackError> {
    let base = test_scope_base(ctx)?;
    let files = write_test_scope_files(ctx)?;
    let env = [
        (
            crate::test_results::BASE_ENV,
            std::ffi::OsStr::new(base.as_str()),
        ),
        (crate::test_results::FILES_ENV, files.as_os_str()),
    ];
    command::run_test_with_env(ctx.top, command, limits, &env, &[]).map(|(ran, _)| ran)
}

/// Run a test command. With a results file, refuse one that already exists,
/// then name the file to the command. With `ask`, the command is a runner that ADLC
/// asks for its results: the arguments of `ask` follow the configured command.
fn run_test(
    ctx: &Ctx,
    command: &str,
    limits: &Limits,
    results: Option<&Path>,
    ask: Option<&crate::test_runner::Ask>,
) -> Result<command::Ran, PackError> {
    let Some(results) = results else {
        return run_scoped_test(ctx, command, limits);
    };
    crate::test_results::prepare(results)?;
    // The command runs from its own folder, so name the file by its full path.
    let results = std::path::absolute(results).unwrap_or_else(|_| results.to_path_buf());
    let asked = match ask {
        Some(ask) => Some(ask.command(command, &results).ok_or_else(|| {
            PackError::new(
                format!(
                    "ADLC cannot name the results file `{}` to `{command}` as one word.",
                    results.display()
                ),
                "Set the system temporary folder to a path without line breaks, then call done.",
            )
        })?),
        None => None,
    };
    let command = asked.as_deref().unwrap_or(command);
    // A runner without a results file option writes the results to its standard output.
    let _copy = ask
        .filter(|ask| ask.format == crate::test_results::GO_JSON)
        .map(|_| command::copy_stdout_to(&results));
    let base = test_scope_base(ctx)?;
    let files = write_test_scope_files(ctx)?;
    command::run_test_with_env(
        ctx.top,
        command,
        limits,
        &[
            (crate::test_results::RESULTS_ENV, results.as_os_str()),
            (
                crate::test_results::BASE_ENV,
                std::ffi::OsStr::new(base.as_str()),
            ),
            (crate::test_results::FILES_ENV, files.as_os_str()),
        ],
        &[],
    )
    .map(|(ran, _)| ran)
}

pub fn build(ctx: &Ctx) -> Verdict {
    verdict(build_check(ctx, false, None))
}

pub fn build_full(ctx: &Ctx) -> Verdict {
    verdict(build_check(ctx, false, None))
}

/// Run the accepted in-memory selection, without a broad-command fallback.
pub fn build_selected(ctx: &Ctx, plan: &crate::related_plan::Plan) -> Verdict {
    verdict(build_check(ctx, false, Some(plan)))
}

/// Post-review build with the same selected-command guarantees as [`build_selected`].
pub fn build_full_selected(ctx: &Ctx, plan: &crate::related_plan::Plan) -> Verdict {
    verdict(build_check(ctx, false, Some(plan)))
}

pub fn review_tests(ctx: &Ctx, step: &str, commands: &[String]) -> Result<(), PackError> {
    trace_tree(ctx);
    let checks = failed_first(ctx.run_dir, step, commands)
        .into_iter()
        .map(|i| CheckCommand {
            id: format!("test-{}", i + 1),
            label: "Review test command".into(),
            command: commands[i].clone(),
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        })
        .collect();
    // A failure only in tests outside the run's change that fail the same way on the run
    // base does not keep the fix open (contract §6, "Tests that fail the same way on the run
    // base"). Build after review runs and records them again.
    let own = changes::base(ctx.run_dir)
        .and_then(|base| changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base))
        .and_then(|changed| Reruns::new(ctx, &changed.paths))
        .ok();
    let mut verify = VerifyBase {
        verifier: crate::base_failures::Verifier::new(),
        own,
        cause: crate::base_failures::REVIEW_CAUSE,
    };
    let result = run_checks_with(
        ctx,
        step,
        checks,
        None,
        None,
        None,
        Some(&mut verify),
        None,
        None,
        None,
        None,
        None,
        None,
    );
    if matches!(&result, Err(error) if error.cause == Some(crate::base_failures::REVIEW_CAUSE)) {
        crate::trace::cause(crate::base_failures::REVIEW_CAUSE);
    }
    result
}

/// The order in which a review rerun of `step` runs `commands`, as indices of `commands`
/// (contract §11, "Quick test rerun after a fix"). When the last failed-test record is of
/// `step`, each command that failed there runs first, then the other commands. Both groups
/// keep the planned order. Every command runs: the record changes only the order.
fn failed_first(run_dir: &Path, step: &str, commands: &[String]) -> Vec<usize> {
    let failed: Vec<String> = crate::failed_tests::last(run_dir)
        .filter(|record| record["step"] == step)
        .and_then(|record| {
            record["commands"].as_array().map(|commands| {
                commands
                    .iter()
                    .filter_map(|command| command["command"].as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default();
    let (mut first, rest): (Vec<usize>, Vec<usize>) =
        (0..commands.len()).partition(|&i| failed.contains(&commands[i]));
    first.extend(rest);
    first
}

/// With a kept related selection, the selection that a review rerun runs: build's selection,
/// extended to the test files that changed since and carried over other changed files, or why
/// there is none. `None` when the run's config does not select related tests.
pub fn review_selection(
    ctx: &Ctx,
) -> Result<Option<Result<crate::related_selection::Reuse, String>>, PackError> {
    match config::test_selection(ctx.top, config::At::Run(ctx.run_dir))? {
        config::TestSelection::Configured => Ok(None),
        setting => {
            let snapshot = changes::snapshot(ctx.top, ctx.run_dir)?;
            Ok(Some(
                crate::related_selection::reuse(ctx, &snapshot, true)
                    .map_err(|why| crate::related_selection::unavailable(setting, why)),
            ))
        }
    }
}

/// Run the commands of a related selection after a review fix, without a broader command,
/// and keep the step-tests record for the run record.
pub fn review_selected_tests(
    ctx: &Ctx,
    step: &str,
    selection: &crate::related_selection::Reuse,
) -> Result<(), PackError> {
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    remember_step_tests(ctx.run_dir, step, selection.record(step, &tree, None));
    review_tests(
        ctx,
        step,
        &selection
            .commands
            .iter()
            .map(|command| command.command.clone())
            .collect::<Vec<_>>(),
    )
}

/// Capture the already-checked minimal change for the subsequent static checks.
pub fn record_minimal(ctx: &Ctx) -> Verdict {
    verdict((|| {
        let snapshot = changes::snapshot(ctx.top, ctx.run_dir)?;
        changes::save_built(ctx.run_dir, &snapshot)
    })())
}
/// The most characters of a command or path that an owner sentence quotes.
const MAX_QUOTED_CHARS: usize = 200;

/// `text` on one line, cut to [`MAX_QUOTED_CHARS`] characters with an ellipsis, for an owner
/// sentence. A backtick becomes an apostrophe, so the quote cannot end early.
pub fn capped(text: &str) -> String {
    let line = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('`', "'");
    if line.chars().count() <= MAX_QUOTED_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_QUOTED_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// One Appendix check that changed after the plan approval, or that runs a file that changed
/// since (contract §4, "Appendix checks at build").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedCheck {
    /// The line for the review packet.
    pub review: String,
    /// A short sentence for the owner, with each quote capped.
    pub owner: String,
    /// The current state of the check or of its file. It changes when the check changes again.
    pub key: String,
}

/// What the Appendix checks hold, compared with the last plan approval.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChecksSinceApproval {
    /// The checks that changed, were added or were removed, and the checks whose run files
    /// changed, were added or were removed.
    pub changed: Vec<ChangedCheck>,
    /// Each line for the review packet, in check order: the changed checks and the checks
    /// whose files ADLC cannot compare, such as a file that it cannot name.
    pub review: Vec<String>,
}

/// The key of a check's current command: a SHA-256 digest, so a long command stays short.
fn command_key(number: usize, command: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    match command {
        None => format!("check {number}: removed"),
        Some(command) => {
            let digest = Sha256::digest(command.as_bytes());
            let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            format!("check {number}: {hex}")
        }
    }
}

/// The Appendix checks compared with the last plan approval (contract §4, "Appendix checks at
/// build"). `None` when the run log names no `planCommit`. An error when ADLC cannot read
/// the approved spec, the current spec or a file that a check runs.
pub fn checks_since_approval(ctx: &Ctx) -> Result<Option<ChecksSinceApproval>, PackError> {
    let Some((commit, approved)) = approved_spec(ctx)? else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(change_dir(ctx).join("spec.md")).map_err(|e| {
        PackError::new(
            format!("Cannot read spec.md: {e}."),
            "Restore spec.md and its Appendix checks, then call done.",
        )
    })?;
    let spec = spec::parse(&text).map_err(problems)?;
    let mut since = ChecksSinceApproval::default();
    let changes = adlc_ticket::approval::check_changes(&approved, &spec);
    let problems = adlc_ticket::approval::changed_checks(&approved, &spec);
    for (change, problem) in changes.into_iter().zip(problems) {
        let number = change.number;
        let owner = match (&change.approved, &change.current) {
            (Some(approved), Some(_)) => format!(
                "Check {number} changed after the owner approved the plan. The approved check is `{}`.",
                capped(approved)
            ),
            (None, _) => format!("Check {number} was added after the owner approved the plan."),
            (Some(approved), None) => format!(
                "Check {number} was removed after the owner approved the plan. The approved check is `{}`.",
                capped(approved)
            ),
        };
        since.review.push(problem.message.clone());
        since.changed.push(ChangedCheck {
            review: problem.message,
            owner,
            key: command_key(number, change.current.as_deref()),
        });
    }
    let tests: Vec<String> = Record::at(ctx)?
        .files()
        .iter()
        .map(|file| file.path.clone())
        .collect();
    for file in crate::check_files::changed_run_files(ctx.top, &commit, &spec.checks(), &tests)? {
        match file {
            crate::check_files::RunFile::Changed {
                problem,
                owner,
                key,
            } => {
                since.review.push(problem.message.clone());
                since.changed.push(ChangedCheck {
                    review: problem.message,
                    owner,
                    key,
                });
            }
            crate::check_files::RunFile::Unverified(problem) => since.review.push(problem.message),
        }
    }
    Ok(Some(since))
}

/// The Appendix checks that changed after the last plan approval, and the files that the
/// approved checks run that changed since, one line each (contract §4, "Appendix checks at
/// build"). It also names each check whose files ADLC cannot compare. Build runs the
/// current checks; the review packet and the gate comment show these.
pub fn checks_changed_after_approval(ctx: &Ctx) -> Result<Vec<String>, PackError> {
    Ok(checks_since_approval(ctx)?
        .map(|since| since.review)
        .unwrap_or_default())
}

/// The plan commit of the last approval, `planCommit` in the run log of `run_dir`. `None` when
/// the log is missing or names none.
pub fn plan_commit(run_dir: &Path) -> Result<Option<String>, PackError> {
    let log = match std::fs::read_to_string(run_dir.join("log.jsonl")) {
        Ok(log) => log,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(PackError::new(
                format!("Cannot read the run log: {error}."),
                "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.",
            ));
        }
    };
    Ok(log.lines().rev().find_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        entry["planCommit"].as_str().map(str::to_string)
    }))
}

/// The last approval's plan commit, `planCommit` in the run log, and the spec
/// that the owner approved, from run state. Older runs read the spec at the plan commit.
/// A run log without `planCommit` gives none.
fn approved_spec(ctx: &Ctx) -> Result<Option<(String, spec::Spec)>, PackError> {
    let restart = "The run's saved state is missing or changed. Ask the owner to restart the run with /adlc-next.";
    let Some(commit) = plan_commit(ctx.run_dir)? else {
        return Ok(None);
    };
    if !adlc_evidence::object_id(&commit) {
        return Err(PackError::new(
            format!(
                "Cannot read spec.md at the approved plan commit {commit}: the run log names no commit."
            ),
            restart,
        ));
    }
    if let Ok(text) = std::fs::read_to_string(ctx.run_dir.join("approved-spec.md")) {
        let spec = spec::parse(&text).map_err(|_| {
            PackError::new(
                "Cannot read the approved spec in run state: it does not parse.",
                restart,
            )
        })?;
        return Ok(Some((commit, spec)));
    }
    let unreadable = |reason: &str| {
        PackError::new(
            format!("Cannot read spec.md at the approved plan commit {commit}: {reason}."),
            restart,
        )
    };
    let object = format!("{commit}:.adlc/changes/{}/spec.md", ctx.folder);
    let output = changes::git(ctx.top, &["cat-file", "blob", &object])?;
    if !output.status.success() {
        return Err(unreadable("git cannot find it"));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| unreadable("it is not UTF-8"))?;
    let spec = spec::parse(&text).map_err(|_| unreadable("it does not parse"))?;
    Ok(Some((commit, spec)))
}

/// The next action of a `build` refusal after ADLC reran only the named failed tests
/// first and one still failed (contract §6, "`build`: the named failed tests first on a
/// retry").
const FAILED_FIRST_NEXT: &str = "Dispatch the builder to fix the failed tests, then call done. ADLC runs only the named failed tests first; when they pass, it runs every build check and test command again.";

/// The result of the failed-tests-first rerun at `build`.
enum FailedFirst {
    /// The step refuses with this error.
    Refuse(PackError),
    /// The failures are verified on the run base, so the step passes with the record and
    /// the run goes on (contract §6, "Tests that fail the same way on the run base").
    OnBase(PackError),
    /// The named failed tests pass alone on the tree where the whole command failed with a
    /// complete report, and none of them is a test of the run. The whole command needs no
    /// second run: each entry is the selected command that counts as passed, with its flaky
    /// pass (contract §6, "`build` and `static-checks`: the named failed tests first on a
    /// retry").
    FlakyPass(Vec<(String, adlc_evidence::FlakyRerun)>),
}

/// After a `build` refusal that named failed tests, run only those named failed tests first
/// (contract §6, "`build` and `static-checks`: the named failed tests first on a retry"). Returns `Ok(Some(..))`
/// when the build refuses at once: cause `test-failed` and a failed-test record when a test
/// of the run still fails, or the timeout refusal when the rerun stops at the time limit.
/// Returns `Ok(None)` when every named test passes, when the record names no test that
/// ADLC can rerun by name, or when only tests outside the run's change failed on another
/// tree or command. The full build then decides on a flaky rerun, the run base or
/// `test-first`. On the same tree and command key, a rerun that fails again runs no full
/// command: when every failure is outside the change, ADLC asks the owner at once with
/// the base verdict, or passes the build when the base fails the same way ("Tests that fail
/// the same way on the run base").
fn failed_tests_first(
    ctx: &Ctx,
    step: &str,
    reruns: &mut Reruns,
    selected_keys: &[String],
    may_settle: bool,
) -> Result<Option<FailedFirst>, PackError> {
    let Some(record) = crate::failed_tests::last(ctx.run_dir) else {
        return Ok(None);
    };
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .ok()
        .map(|subject| subject.git_tree);
    let same_tree = tree.is_some() && record["tree"].as_str() == tree.as_deref();
    let before: Vec<String> = crate::test_failure::before_change(ctx.run_dir)
        .map(|before| before.names())
        .unwrap_or_default();
    let named_reruns = crate::failed_tests::named_reruns(&record, step, &before);
    let recorded_commands = record["commands"].as_array().map_or(0, Vec::len);
    let mut passed: Vec<(String, adlc_evidence::FlakyRerun)> = Vec::new();
    let mut recorded_tests: Vec<crate::test_targets::FailedTest> = Vec::new();
    for (index, named) in named_reruns.iter().cloned().enumerate() {
        let check = CheckCommand {
            id: format!("test-failed-first-{index}"),
            label: "Failed test command (only the tests that failed before)".into(),
            command: named.rerun,
            source: CheckSource::Test {
                results: None,
                ask: None,
            },
        };
        let remaining = ctx
            .deadline
            .saturating_duration_since(adlc_base::clock::now());
        let settled = crate::test_overlap::settle(ctx, step, std::slice::from_ref(&check.command));
        if let Some(error) =
            crate::test_command_guard::before_command(ctx, &settled, &check.command, remaining)
        {
            return Err(error);
        }
        let ran = match crate::trace::command_rerun(|| {
            crate::trace::without_causes(|| check.run(ctx, step))
        }) {
            Ok(ran) => ran,
            Err(_) => return Ok(None),
        };
        if ran.passed() {
            // The failed tests pass alone. The earlier report must have been complete, so
            // that no other test failed or stayed unrun.
            if let Some(earlier) = crate::failed_tests::recorded_failure(&record, &named.command)
                && crate::failed_tests::complete_report(&earlier)
            {
                let mut failed = named.tests.clone();
                failed.sort();
                failed.dedup();
                // A name alone has no target, so a test is the run's own by the functions
                // that the run's files define.
                if earlier.targets.is_empty() {
                    recorded_tests.extend(named.tests.iter().map(|name| {
                        crate::test_targets::FailedTest {
                            target: String::new(),
                            name: name.clone(),
                        }
                    }));
                } else {
                    recorded_tests.extend(earlier.targets.iter().cloned());
                }
                passed.push((
                    named.command.clone(),
                    adlc_evidence::FlakyRerun {
                        command: named.command.clone(),
                        exit: crate::failed_tests::exit_code(&earlier.exit),
                        failed,
                        rerun: check.command.clone(),
                        first_log: adlc_evidence::flaky_log(earlier.tail.as_bytes()),
                        rerun_log: flaky_log(ctx, step, &check.id, &ran),
                    },
                ));
            }
            continue;
        }
        if ran.exit == Exit::TimedOut {
            crate::test_overlap::record_timeout(
                ctx,
                step,
                &check.command,
                &check.id,
                u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                step_budget(ctx.top, ctx.run_dir),
                remaining,
            );
            crate::failed_tests::clear(ctx.run_dir)?;
            let full = full_output(ctx, step, &check, &ran);
            let progress = crate::test_targets::CargoProgress::of(&full);
            if !progress.failed {
                let mut facts = vec![format!(
                    "{} (`{}`) ran for {} s, and ADLC stopped it at the step time limit.",
                    check.label,
                    check.command,
                    ran.took.as_secs()
                )];
                facts.push(progress.text());
                if let Some(note) = crate::load_wait::timeout_note(ctx.run_dir, &check.command) {
                    facts.push(note);
                }
                facts.push(TIMED_OUT_CAUSE_TEXT.into());
                crate::trace::cause(TIMED_OUT_CAUSE);
                return Ok(Some(FailedFirst::Refuse(
                    PackError::new(facts.join("\n"), TIMED_OUT_NEXT.to_owned())
                        .with_cause(TIMED_OUT_CAUSE),
                )));
            }
            crate::trace::cause("test-failed");
            return Ok(Some(FailedFirst::Refuse(PackError::new(
                format!(
                    "{} (`{}`) failed with a timeout.\n{}",
                    check.label,
                    check.command,
                    shown_output(ctx, step, &check, &ran)
                ),
                FAILED_FIRST_NEXT.to_owned(),
            ))));
        }
        let exit = exit_text(ran.exit);
        let output = saved_output(ctx, step, &check.id, &ran);
        let failed = crate::failed_tests::Failed::of(&named.command, &exit, &output);
        reruns.note_failure(ctx, step, &check, &ran);
        let own = !reruns.failed.frozen.is_empty()
            || !reruns.failed.changed.is_empty()
            || !reruns.failed.tests.frozen.is_empty()
            || !reruns.failed.tests.changed.is_empty();
        if same_tree && selected_keys.contains(&crate::command::running::key(&named.command)) {
            let earlier = crate::failed_tests::recorded_failure(&record, &named.command)
                .unwrap_or_else(|| failed.clone());
            let outside_only = !own
                && reruns.failed.unclassified.is_empty()
                && (!reruns.failed.tests.untouched.is_empty()
                    || !reruns.failed.untouched.is_empty());
            let mut next = FAILED_FIRST_NEXT.to_owned();
            if matches!(ran.exit, Exit::Code(_))
                && let Some((targets, rerun)) = crate::test_targets::cargo_failed_rerun(
                    &named.command,
                    ran.stderr.as_deref(),
                    &output,
                )
            {
                next.push_str(&format!(
                    " To reproduce the failure quickly, rerun only the failed test targets {} with `{rerun}`.",
                    backticked(&targets)
                ));
            }
            let text =
                crate::failed_tests::refusal_text(ctx.run_dir, std::slice::from_ref(&earlier));
            let base = if outside_only {
                let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
                    .ok()
                    .map(|subject| subject.git_tree);
                let mut verifier = crate::base_failures::Verifier::new();
                let outcome = verifier.verify_narrow_repeat(
                    ctx,
                    step,
                    &check.id,
                    &named.command,
                    &check.command,
                    &ran,
                    &output,
                    &|test| {
                        !own && reruns.kind_of(
                            ctx,
                            &crate::test_targets::FailedTest {
                                target: test.target.clone(),
                                name: test.name.clone(),
                            },
                        ) == (false, false)
                    },
                );
                let verdict = verifier.verdict();
                crate::base_failures::save_verdict(
                    ctx.run_dir,
                    tree.as_deref().unwrap_or_default(),
                    verifier.records(),
                    &verdict,
                )?;
                let rule = outcome.rule();
                if rule.continues() {
                    match rule {
                        crate::base_failures::Rule::KnownOnBase => {
                            verifier.save_known(ctx, step)?;
                        }
                        crate::base_failures::Rule::SameOnBase => {
                            verifier.save(ctx, step)?;
                        }
                        crate::base_failures::Rule::Refuse => {}
                    }
                    crate::trace::cause(crate::base_failures::BUILD_CAUSE);
                    let why = if rule == crate::base_failures::Rule::KnownOnBase {
                        "Each failed test is a known base failure: ADLC saw it fail on the run base earlier in this run. The base check did not fail them the same way this time."
                    } else {
                        "Each failed test also fails the same way on the run base, before the change: ADLC ran only those failed tests there, and the same tests failed with the same failure lines."
                    };
                    let message = format!(
                        "Nothing changed since the last {step} check on this tree. ADLC ran only the named failed tests of `{}` again (`{}`), and they failed with {exit}. {why}\nThe earlier failure was:\n{}\n{}",
                        named.command, check.command, earlier.tail, text
                    );
                    return Ok(Some(FailedFirst::OnBase(
                        PackError::new(message, ON_BASE_NEXT.to_owned())
                            .with_cause(crate::base_failures::BUILD_CAUSE),
                    )));
                }
                Some((verdict, verifier))
            } else {
                None
            };
            crate::trace::cause("test-failed");
            let mut message = format!(
                "Nothing changed since the last {step} check on this tree. ADLC ran only the named failed tests of `{}` again (`{}`), and they failed with {exit}.\nThe earlier failure was:\n{}\n{}",
                named.command, check.command, earlier.tail, text
            );
            if let Some((verdict, _)) = base {
                message.push_str(&format!(
                    "\nThe base verdict is `{}`: {}",
                    verdict.as_str(),
                    base_verdict_sentence(&verdict)
                ));
                if verdict == crate::base_failures::BaseVerdict::PassesOnBase {
                    next = format!("{FAILED_FIRST_NEXT}{PASSES_ON_BASE_NEXT}");
                    return Ok(Some(FailedFirst::Refuse(PackError::new(message, next))));
                }
                crate::trace::cause(UNCHANGED_FAILURE_CAUSE);
                next = format!(
                    "ADLC asked the owner to decide how to go on. The question names the base verdict `{}`.",
                    verdict.as_str()
                );
                return Ok(Some(FailedFirst::Refuse(
                    PackError::new(message, next).with_cause(UNCHANGED_FAILURE_CAUSE),
                )));
            }
            return Ok(Some(FailedFirst::Refuse(PackError::new(message, next))));
        }
        if !own {
            // The full build classifies the failure again from its own command.
            reruns.failed = Default::default();
            return Ok(None);
        }
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .ok()
            .map(|subject| subject.git_tree);
        crate::failed_tests::save(
            ctx.run_dir,
            step,
            tree.as_deref(),
            std::slice::from_ref(&failed),
        );
        crate::trace::cause("test-failed");
        let mut next = FAILED_FIRST_NEXT.to_owned();
        if matches!(ran.exit, Exit::Code(_))
            && let Some((targets, rerun)) = crate::test_targets::cargo_failed_rerun(
                &named.command,
                ran.stderr.as_deref(),
                &output,
            )
        {
            next.push_str(&format!(
                " To reproduce the failure quickly, rerun only the failed test targets {} with `{rerun}`.",
                backticked(&targets)
            ));
        }
        if !failed.tests.is_empty() && failed.tests.iter().any(|name| before.contains(name)) {
            next.push_str(crate::failed_tests::BASE_FAILURE_NEXT);
        }
        let message = format!(
            "ADLC ran only the named failed tests of `{}` first (`{}`), and they failed with {exit}.\n{}\n{}",
            named.command,
            check.command,
            shown_output(ctx, step, &check, &ran),
            crate::failed_tests::refusal_text(ctx.run_dir, std::slice::from_ref(&failed)),
        );
        return Ok(Some(FailedFirst::Refuse(PackError::new(message, next))));
    }
    // Every failed command of the record has a rerun that passed, and the earlier report of
    // each was complete: the whole command ran to its end and only these tests failed. A
    // second whole run on the same tree proves nothing more, so the command counts as passed
    // with a flaky pass, as it does when the rerun follows at once.
    if may_settle
        && step == "build"
        && same_tree
        && recorded_commands > 0
        && passed.len() == recorded_commands
        && passed.len() == named_reruns.len()
        && passed
            .iter()
            .all(|(command, _)| selected_keys.contains(&crate::command::running::key(command)))
        && reruns.protected.is_empty()
        && reruns.unsure.is_empty()
        && !reruns.has_modules()
        && recorded_tests.iter().all(|test| reruns.outside(ctx, test))
    {
        return Ok(Some(FailedFirst::FlakyPass(passed)));
    }
    Ok(None)
}

/// A sentence for a base verdict in a refusal message or owner question.
pub fn base_verdict_sentence(verdict: &crate::base_failures::BaseVerdict) -> String {
    use crate::base_failures::BaseVerdict;
    match verdict {
        BaseVerdict::SameComplete | BaseVerdict::SameNarrow => {
            "the failed tests fail the same way on the run base, before the change.".into()
        }
        BaseVerdict::SeenOnBase => {
            "the failed tests are known to have failed on the run base earlier in this run, and the base check passed them or failed them with other lines.".into()
        }
        BaseVerdict::PassesOnBase => {
            "the failed tests pass on the run base with the same git setup, so this change can cause them.".into()
        }
        BaseVerdict::Differs => {
            "the run base gives another failure line or result for the failed tests.".into()
        }
        BaseVerdict::NoVerdict(reason) => format!("ADLC has no usable base verdict: {reason}."),
    }
}

fn build_check(
    ctx: &Ctx,
    full: bool,
    plan: Option<&crate::related_plan::Plan>,
) -> Result<(), PackError> {
    if plan.is_some() {
        selected_scope(ctx.run_dir, None);
    } else {
        clear_selected_scope(ctx.run_dir);
    }
    clear_related_tests(ctx.run_dir);
    clear_flaky(ctx.run_dir)?;
    clear_unproven(ctx.run_dir)?;
    crate::test_failure::clear(ctx.run_dir)?;
    crate::base_failures::clear(ctx.run_dir)?;
    crate::base_failures::clear_known_statement(ctx.run_dir)?;
    crate::base_failures::clear_verdict(ctx.run_dir)?;
    let (built, _, on_base) = build_checked(ctx, "build", full, plan).map_err(|mut error| {
        let head_failures = crate::head_failures::names_in(ctx.run_dir);
        if !head_failures.is_empty() && !error.message.contains("head failures of the commits") {
            error.message.push_str(&format!(
                "\nThe commits have head failures from `base-proof` that must pass: {}. Change the code of the commits, or change a test of the commits only when that test is wrong.",
                backticked(&head_failures)
            ));
        }
        ensure_fix_all(&mut error.next);
        error
    })?;
    changes::save_built(ctx.run_dir, &built)?;
    // The tree was built and its tests ran, but the check failed in tests that fail the same
    // way on the run base. ADLC records the failure and the run goes on. The failed-test
    // record must not start a failed-first rerun on a later build.
    if on_base.is_some() {
        crate::failed_tests::clear(ctx.run_dir)?;
    }
    on_base.map_or(Ok(()), Err)
}

/// The run file that names the flaky passes of the last passing test run. ADLC
/// records it as `flaky-test` evidence on the statement of `step` (contract §6).
pub const FLAKY_FILE: &str = "flaky-tests.json";

pub(crate) fn clear_flaky(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(FLAKY_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove the old {FLAKY_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

pub(crate) fn save_flaky(
    ctx: &Ctx,
    step: &str,
    flaky: Vec<adlc_evidence::FlakyRerun>,
) -> Result<(), PackError> {
    if flaky.is_empty() {
        return Ok(());
    }
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    let record = adlc_evidence::FlakyEvidence {
        schema: adlc_evidence::FLAKY_SCHEMA.into(),
        step: step.into(),
        tree,
        reruns: flaky,
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| {
        PackError::new(
            format!("Cannot encode {FLAKY_FILE}: {e}."),
            "Call done to rerun the tests.",
        )
    })?;
    std::fs::write(ctx.run_dir.join(FLAKY_FILE), bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {FLAKY_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The flaky passes that the last check of `step` saved, for its statement. The record
/// must name `step` and `tree`, the tree that the statement certifies.
pub fn statement_flaky(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<Vec<u8>>, PackError> {
    let bytes = match std::fs::read(run_dir.join(FLAKY_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot read {FLAKY_FILE}: {e}."),
                format!("Make the run folder readable, then call done to rerun {step}."),
            ));
        }
    };
    let record: adlc_evidence::FlakyEvidence = serde_json::from_slice(&bytes).map_err(|e| {
        PackError::new(
            format!("Cannot read {FLAKY_FILE}: {e}."),
            format!("Call done to rerun {step}."),
        )
    })?;
    if record.step != step {
        // Another step's check saved it; this statement ran no tests that flaked.
        return Ok(None);
    }
    if let Some(problem) = record.shape_problem() {
        return Err(PackError::new(
            format!("{FLAKY_FILE} is not a valid flaky-pass record: {problem}."),
            format!("Call done to rerun {step}."),
        ));
    }
    if record.tree != tree {
        return Err(PackError::new(
            format!("{FLAKY_FILE} names another tree than the one {step} checked."),
            format!("Call done to rerun {step}."),
        ));
    }
    Ok(Some(bytes))
}

/// The run file that names the frozen test files that the last passing test run did not
/// prove to run. ADLC records it as `unproven-tests` evidence on the statement of
/// `step` (contract §11.1, "Frozen tests that ADLC did not prove").
pub const UNPROVEN_FILE: &str = "unproven-tests.json";

/// The unproven-tests record of the last check in this process, by run folder: the step and
/// the record bytes, or no bytes when that check proved every frozen test. The statement
/// recorder reads it first, so a process that the tests leave behind cannot hide the record by
/// removing or rewriting the run file.
static CHECKED_UNPROVEN: std::sync::Mutex<Vec<CheckedUnproven>> = std::sync::Mutex::new(Vec::new());

/// A run folder, the step whose check ran, and the record bytes of that check, if any.
type CheckedUnproven = (PathBuf, String, Option<Vec<u8>>);

/// Keep the result of a check of `step` for `run_dir` in memory.
fn remember_unproven(run_dir: &Path, step: &str, bytes: Option<Vec<u8>>) {
    let mut checked = CHECKED_UNPROVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    checked.retain(|(dir, _, _)| dir != run_dir);
    checked.push((run_dir.to_path_buf(), step.to_string(), bytes));
}

/// The record that a check in this process kept for `run_dir`. `None` when no check of this
/// process ran for it.
fn remembered_unproven(run_dir: &Path) -> Option<(String, Option<Vec<u8>>)> {
    CHECKED_UNPROVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(dir, _, _)| dir == run_dir)
        .map(|(_, step, bytes)| (step.clone(), bytes.clone()))
}

fn clear_unproven(run_dir: &Path) -> Result<(), PackError> {
    CHECKED_UNPROVEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(dir, _, _)| dir != run_dir);
    match std::fs::remove_file(run_dir.join(UNPROVEN_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove the old {UNPROVEN_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

fn save_unproven(
    ctx: &Ctx,
    step: &str,
    unproven: crate::test_runner::Unproven,
) -> Result<(), PackError> {
    if unproven.files.is_empty() {
        remember_unproven(ctx.run_dir, step, None);
        return Ok(());
    }
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    let record = adlc_evidence::UnprovenTests {
        schema: adlc_evidence::UNPROVEN_SCHEMA.into(),
        step: step.into(),
        tree,
        files: unproven.files,
        commands: unproven.commands,
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| {
        PackError::new(
            format!("Cannot encode {UNPROVEN_FILE}: {e}."),
            "Call done to rerun the tests.",
        )
    })?;
    remember_unproven(ctx.run_dir, step, Some(bytes.clone()));
    std::fs::write(ctx.run_dir.join(UNPROVEN_FILE), bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {UNPROVEN_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The frozen tests that the last check of `step` did not prove to run, for its statement.
/// The record must name `step` and `tree`, the tree that the statement certifies.
///
/// When a check of this process ran for `run_dir`, the record comes from memory, and the run
/// file does not count. Only a statement without such a check reads the run file.
pub fn statement_unproven(
    run_dir: &Path,
    step: &str,
    tree: &str,
) -> Result<Option<Vec<u8>>, PackError> {
    let remembered = remembered_unproven(run_dir);
    let read = match remembered {
        Some((checked, bytes)) if checked == step => Ok(bytes),
        // Another step's check ran last; this statement ran no tests.
        Some(_) => return Ok(None),
        None => std::fs::read(run_dir.join(UNPROVEN_FILE)).map(Some),
    };
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot read {UNPROVEN_FILE}: {e}."),
                format!("Make the run folder readable, then call done to rerun {step}."),
            ));
        }
    };
    let record: adlc_evidence::UnprovenTests = serde_json::from_slice(&bytes).map_err(|e| {
        PackError::new(
            format!("Cannot read {UNPROVEN_FILE}: {e}."),
            format!("Call done to rerun {step}."),
        )
    })?;
    if record.step != step {
        // Another step's check saved it; this statement ran no tests.
        return Ok(None);
    }
    if let Some(problem) = record.shape_problem() {
        return Err(PackError::new(
            format!("{UNPROVEN_FILE} is not a valid record: {problem}."),
            format!("Call done to rerun {step}."),
        ));
    }
    if record.tree != tree {
        return Err(PackError::new(
            format!("{UNPROVEN_FILE} names another tree than the one {step} checked."),
            format!("Call done to rerun {step}."),
        ));
    }
    Ok(Some(bytes))
}

/// With `test.broadTests` set to `ci`, `build` runs only the test targets of the changed
/// tests and of the tests of test-first. CI runs the broad tests (contract §11, "Broad
/// tests in CI"). A command that the pack cannot limit runs as configured. In both modes,
/// inert files add no test command ([`without_inert_files`]).
fn narrow_for_ci(
    ctx: &Ctx,
    selected: config::SelectedTest,
    changed: &[String],
    frozen: &Record,
) -> Result<config::SelectedTest, PackError> {
    Ok(narrow_for_ci_with(ctx, selected, changed, frozen, true)?.0)
}

fn narrow_for_ci_with(
    ctx: &Ctx,
    selected: config::SelectedTest,
    changed: &[String],
    frozen: &Record,
    record: bool,
) -> Result<
    (
        config::SelectedTest,
        Vec<crate::test_targets::NarrowFallback>,
    ),
    PackError,
> {
    // Rule 8 ran test.command only for files that change no test result by themselves. In
    // both modes `build` runs the entries of the other files, or no test command when
    // there are none (contract §11, "Scoped test commands", rule 8).
    let selected = without_inert_files(selected);
    if selected.skipped || config::ci_checks(ctx.top, config::At::Run(ctx.run_dir))?.is_none() {
        return Ok((selected, Vec::new()));
    }
    let packs = manifest::builtin()?;
    let data = test_data_at_run_base(ctx)?;
    let mut tests: Vec<String> = changed
        .iter()
        .filter(|path| {
            ctx.top.join(path).is_file()
                && (crate::test_data::is_test_or_data(packs, &data, path)
                    || crate::test_targets::library_test_file(ctx.top, path))
        })
        .cloned()
        .collect();
    for path in frozen.existing_paths(ctx.top) {
        if !tests.contains(&path) {
            tests.push(path);
        }
    }
    tests.sort();
    let data_files: Vec<String> = tests
        .iter()
        .filter(|path| data.covers(path))
        .cloned()
        .collect();
    let base = changes::base(ctx.run_dir)?;
    if record {
        let narrowed = crate::test_targets::for_changed_tests_with_data_at(
            ctx.top,
            &selected,
            &tests,
            &data_files,
            &base,
        );
        Ok((narrowed, Vec::new()))
    } else {
        Ok(
            crate::test_targets::for_changed_tests_with_data_fallback_at(
                ctx.top,
                &selected,
                &tests,
                &data_files,
                &base,
            ),
        )
    }
}

/// The uncovered files that can be the reason for a whole-suite run: all but the inert ones.
fn uncovered_code_files(uncovered: &[String]) -> Vec<String> {
    uncovered
        .iter()
        .filter(|file| !crate::scope_derive::is_inert(file))
        .cloned()
        .collect()
}

/// `selected` without the inert files that made rule 8 select `test.command`. `build` runs the
/// entries that cover the other files, in `local` and in `ci` mode. With no such entry it runs
/// no test command: a document or an image changes no test result by itself, and every
/// done-when check still runs (contract §11, "Scoped test commands", rule 8). A change of only
/// CI-only files runs no test command either ("Broad tests in CI").
fn without_inert_files(selected: config::SelectedTest) -> config::SelectedTest {
    if selected.selects_nothing() {
        return config::SelectedTest {
            skipped: true,
            ..selected
        };
    }
    if selected.paths.is_some()
        || selected.uncovered.is_empty()
        || !crate::scope_derive::all_inert(&selected.uncovered)
    {
        return selected;
    }
    let mut partial = selected.partial.into_iter();
    let Some(first) = partial.next() else {
        return config::SelectedTest {
            uncovered: Vec::new(),
            partial: Vec::new(),
            skipped: true,
            ..selected
        };
    };
    config::SelectedTest {
        command: first.command,
        paths: Some(first.paths),
        more: partial.collect(),
        uncovered: Vec::new(),
        partial: Vec::new(),
        derived: first.derived,
        skipped: false,
        ci_only: selected.ci_only,
        config_keeps_tests: selected.config_keeps_tests,
    }
}

/// The first-time notice of the `build` packet when the selected test command is the whole
/// suite (contract §6, "A test outside the change fails" and §11.1, "Broad tests in CI").
/// Names the reason and the config change that narrows the build tests.
pub fn whole_suite_build_notice(ctx: &Ctx) -> Option<String> {
    let before_base = changes::base(ctx.run_dir).ok()?;
    let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &before_base).ok()?;
    let scope_paths = match &ctx.round_base {
        Some(base) => {
            changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, base)
                .ok()?
                .paths
        }
        None => changed.paths.clone(),
    };
    let frozen = Record::at_with(ctx, Some(&changed.paths)).ok()?;
    match config::test_selection(ctx.top, config::At::Run(ctx.run_dir)).ok()? {
        config::TestSelection::Configured => {}
        config::TestSelection::Related => return None,
        config::TestSelection::Auto => match resolve_auto_inner(ctx, &scope_paths, &frozen).ok()? {
            Resolved::Related { .. } => return None,
            Resolved::Configured { keep: Some(_), .. } => return None,
            Resolved::Configured { keep: None, .. } => {}
        },
    }
    let selected = selected_for_build(ctx, &scope_paths, &frozen).ok()?;
    let configured = config::test_command(ctx.top, config::At::Run(ctx.run_dir))
        .ok()
        .flatten();
    let whole =
        selected.paths.is_none() || configured.as_deref() == Some(selected.command.as_str());
    if !whole {
        return None;
    }
    let command = selected.command.clone();
    // An inert file never is the reason for a whole-suite run.
    let uncovered = uncovered_code_files(&selected.uncovered);
    let (narrowed, reasons) =
        narrow_for_ci_with(ctx, selected, &scope_paths, &frozen, false).ok()?;
    if narrowed.skipped {
        return None;
    }
    if !uncovered.is_empty() {
        let paths = backticked(&uncovered);
        let ci = config::ci_checks(ctx.top, config::At::Run(ctx.run_dir))
            .ok()
            .flatten()
            .is_some();
        let fixes = cheapest_fixes(&uncovered, ci, &paths);
        return Some(format!(
            "The selected `build` test command `{command}` is the whole suite: no `test.scopes` entry covers {paths}. To narrow it, {fixes}add a `test.scopes` entry on the base branch that covers {paths} with a narrower command."
        ));
    }
    if narrowed.paths.is_some() {
        return None;
    }
    let reason = reasons.first()?;
    let reason = match reason {
        crate::test_targets::NarrowFallback::DataFile(files) => {
            let files = backticked(files);
            format!("`{}` for {files}", reason.as_str())
        }
        other => format!("`{}`", other.as_str()),
    };
    Some(format!(
        "The selected `build` test command `{command}` is the whole suite: narrowing fell back with {reason}. To narrow it, add a `test.scopes` entry on the base branch that covers the changed test files with a command ADLC can narrow, such as `cargo test -p <package>` or `cargo test --test <target>`."
    ))
}

/// The fixes that cost less than a new `test.scopes` entry, cheapest first, each followed by
/// `; or `, for the whole-suite notice (contract §11.1, "Broad tests in CI"). A file that no
/// built-in pack owns, such as a lock, CI or agent file, fits `test.ciOnlyPaths`, which needs
/// `test.broadTests: "ci"`. A code file fits `test.broadTests: "ci"`, which limits the
/// whole suite to the changed tests. Empty when neither fits.
fn cheapest_fixes(uncovered: &[String], ci: bool, paths: &str) -> String {
    let owned = manifest::builtin().map_or(true, |packs| {
        uncovered
            .iter()
            .any(|file| packs.iter().any(|pack| pack.owns(file)))
    });
    let mut fixes = Vec::new();
    if !owned {
        fixes.push(if ci {
            format!("list {paths} in `test.ciOnlyPaths` on the base branch when CI tests them")
        } else {
            format!(
                "set `test.broadTests` to `\"ci\"` with `test.ciChecks` on the base branch and list {paths} in `test.ciOnlyPaths` when CI tests them"
            )
        });
    } else if !ci {
        fixes.push(
            "set `test.broadTests` to `\"ci\"` with `test.ciChecks` on the base branch, so that `build` runs only the changed tests"
                .to_owned(),
        );
    }
    fixes.iter().map(|fix| format!("{fix}; or ")).collect()
}

/// The statement evidence of a run whose broad tests CI runs: the CI checks of the run's
/// config (contract §9, "Broad tests evidence"). `None` when the broad tests run locally.
pub fn statement_broad_tests(
    top: &Path,
    run_dir: &Path,
) -> Result<Option<serde_json::Value>, PackError> {
    Ok(
        config::ci_checks(top, config::At::Run(run_dir))?.map(|checks| {
            serde_json::json!({
                "schema": adlc_evidence::BROAD_TESTS_SCHEMA,
                "broadTests": "ci",
                "ciChecks": checks,
            })
        }),
    )
}

/// Refuse a selection that was made for a different committed tree.
fn check_selected_tree(ctx: &Ctx, expected: &str) -> Result<(), PackError> {
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|error| PackError::new(error.message, error.next))?
        .git_tree;
    if tree.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(PackError::new(
            "The related-test plan names a different tree than the checked tree.",
            "Select related tests again for the current tree, then call done. Do not run a broad fallback.",
        ).with_cause("related-tests-stale"))
    }
}

/// Remove only the runner wrappers whose argument passing is known.
fn selected_runner_words(command: &str) -> Vec<String> {
    let words = crate::command::words(command);
    let Some((program, args)) = words.split_first() else {
        return words;
    };
    let name = Path::new(program)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let skip = match name {
        "npx" | "bunx" => usize::from(args.first().is_some_and(|arg| arg == "--no-install")),
        "pnpm" | "yarn" | "bundle" if args.first().is_some_and(|arg| arg == "exec") => 1,
        "npm"
            if args
                .get(..3)
                .is_some_and(|prefix| prefix == ["exec", "--no", "--"]) =>
        {
            3
        }
        _ => return words,
    };
    args.get(skip..).unwrap_or_default().to_vec()
}

/// Recognize Cargo's untargeted suite forms, even when their options differ from config.
fn known_broad_cargo(command: &str) -> bool {
    let words = selected_runner_words(command);
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    if Path::new(program)
        .file_stem()
        .and_then(|name| name.to_str())
        != Some("cargo")
    {
        return false;
    }
    let args = if args.first().is_some_and(|arg| arg.starts_with('+')) {
        &args[1..]
    } else {
        args
    };
    let args = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["test", rest @ ..] => rest.to_vec(),
        ["nextest", "run", rest @ ..] => rest.to_vec(),
        _ => return false,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if matches!(
            arg,
            "--test" | "--bin" | "--example" | "--bench" | "-E" | "--filter-expr"
        ) || [
            "--test=",
            "--bin=",
            "--example=",
            "--bench=",
            "--filter-expr=",
        ]
        .iter()
        .any(|prefix| arg.starts_with(prefix))
        {
            return false;
        }
        if arg == "--" {
            return !args.any(|word| !word.starts_with('-'));
        }
        if matches!(
            arg,
            "-p" | "--package"
                | "-F"
                | "--features"
                | "-j"
                | "--jobs"
                | "--profile"
                | "--target"
                | "--target-dir"
                | "--manifest-path"
                | "--message-format"
                | "--config"
                | "--config-file"
                | "--user-config-file"
                | "--tool-config-file"
                | "--build-jobs"
                | "--cargo-profile"
                | "--test-threads"
                | "--status-level"
                | "--final-status-level"
                | "--failure-output"
                | "--success-output"
                | "--color"
        ) {
            if args.next().is_none() {
                return false;
            }
        } else if !arg.starts_with('-') {
            return false;
        }
    }
    true
}

fn known_broad_runner(command: &str) -> bool {
    if known_broad_cargo(command) {
        return true;
    }
    let words = selected_runner_words(command);
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let name = Path::new(program)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !matches!(
        name,
        "vitest" | "jest" | "node" | "rspec" | "playwright" | "rails"
    ) {
        return false;
    }
    if (name == "node" && !args.iter().any(|arg| arg == "--test"))
        || (name == "rails" && args.first().is_none_or(|arg| arg != "test"))
    {
        return false;
    }
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if matches!(
            arg,
            "-t" | "--testNamePattern"
                | "--test-name-pattern"
                | "--grep"
                | "-g"
                | "--runTestsByPath"
        ) || ["--testNamePattern=", "--test-name-pattern=", "--grep="]
            .iter()
            .any(|prefix| arg.starts_with(prefix))
        {
            return false;
        }
        if matches!(
            arg,
            "--project"
                | "--config"
                | "-c"
                | "--reporter"
                | "--test-reporter"
                | "--format"
                | "-f"
                | "--workers"
                | "--seed"
                | "--rootDir"
        ) {
            if args.next().is_none() {
                return false;
            }
        } else if !arg.starts_with('-') && !matches!(arg, "run" | "test") {
            return false;
        }
    }
    true
}

/// The line of a failed custom command of a related-test plan: no pack knows it, so ADLC
/// cannot verify which tests it ran (contract §11.1, "Related test selection").
fn unverified_text(command: &str) -> String {
    format!(
        "ADLC could not verify the custom command `{}`: no pack knows it, so ADLC cannot tell which tests it ran or which of them failed. Read its log to find the failed tests.",
        capped(command)
    )
}

pub(crate) fn selected_runner(command: &str) -> crate::related_results::Runner {
    use crate::related_results::Runner;
    let words = selected_runner_words(command);
    let Some((program, args)) = words.split_first() else {
        return Runner::Other;
    };
    let name = Path::new(program)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    match name {
        "cargo" => {
            let args = if args.first().is_some_and(|arg| arg.starts_with('+')) {
                &args[1..]
            } else {
                args
            };
            match args
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
            {
                ["test", ..] => Runner::CargoTest,
                ["nextest", "run", ..] => Runner::CargoNextest,
                _ => Runner::Other,
            }
        }
        "vitest" => Runner::Vitest,
        "jest" => Runner::Jest,
        "node" if args.iter().any(|arg| arg == "--test") => Runner::NodeTest,
        "rspec" => Runner::Rspec,
        "rails" if args.first().is_some_and(|arg| arg == "test") => Runner::Minitest,
        "ruby" if args.iter().any(|arg| arg.ends_with("_test.rb")) => Runner::Minitest,
        "playwright" if args.first().is_some_and(|arg| arg == "test") => Runner::Playwright,
        _ => Runner::Other,
    }
}

fn remember_related_tests(
    run_dir: &Path,
    step: &str,
    source: &str,
    plan: &crate::related_plan::Plan,
    counts: &[crate::related_results::Count],
    gaps: Option<serde_json::Value>,
) {
    let commands: Vec<_> = plan.commands.iter().enumerate().map(|(index, command)| {
        let count = counts.get(index).copied().unwrap_or(crate::related_results::Count::Unknown);
        let result = match count {
            crate::related_results::Count::KnownZero => serde_json::json!("zero"),
            crate::related_results::Count::KnownPositive(count) => serde_json::json!(count),
            crate::related_results::Count::Unknown => serde_json::json!("unknown"),
        };
        serde_json::json!({
            "command": command.command,
            "reason": command.reason,
            "tests": command.tests.iter().map(|test| serde_json::json!({"path":test.path,"name":test.name})).collect::<Vec<_>>(),
            "verified": false,
            "count": result,
            "warning": (count == crate::related_results::Count::KnownZero).then_some("The runner reported zero executed tests."),
        })
    }).collect();
    let value = serde_json::json!({
        "schema": "adlc.related-tests-run/1", "step": step, "tree": plan.tree,
        "source": source, "commands": commands, "uncertainty": plan.uncertainty,
        "runTimePathGaps": gaps,
    });
    let mut records = CHECKED_RELATED_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    records.retain(|(dir, _, _, _)| dir != run_dir);
    records.push((
        run_dir.to_path_buf(),
        step.to_string(),
        plan.tree.to_ascii_lowercase(),
        value,
    ));
}

fn refuse_zero_frozen(
    plan: &crate::related_plan::Plan,
    frozen: &Record,
    counts: &[crate::related_results::Count],
) -> Result<(), PackError> {
    for file in frozen
        .files()
        .iter()
        .filter(|file| file.sha256 != "deleted")
    {
        let covering: Vec<usize> = plan
            .commands
            .iter()
            .enumerate()
            .filter(|(_, command)| command.tests.iter().any(|test| test.path == file.path))
            .map(|(index, _)| index)
            .collect();
        if !covering.is_empty()
            && covering
                .iter()
                .all(|index| counts.get(*index) == Some(&crate::related_results::Count::KnownZero))
        {
            return Err(selection_error(format!(
                "The selected commands reported zero tests for frozen test `{}`.",
                file.path
            )));
        }
    }
    Ok(())
}

fn selection_error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Select a usable related-test plan for the current tree, then call done. Do not run a broad fallback.",
    )
}

fn invalid_selection(message: impl Into<String>) -> PackError {
    let mut error = selection_error(message);
    error.kind = crate::ErrorKind::Refusal("related-tests-invalid");
    error
}

/// A readable package script edited by the change is a bad agent selection. An unreadable
/// package file keeps the existing script guard's ordinary error instead.
fn agent_selected_scripts(ctx: &Ctx, base: &str, commands: &[&str]) -> Result<(), PackError> {
    for command in commands {
        let Some(script) = crate::test_proof::script_of(command) else {
            continue;
        };
        let Some(texts) =
            crate::static_commands::script_texts(ctx.top, base, &script.file, &script.name)
        else {
            continue;
        };
        if !texts.in_base {
            continue;
        }
        if texts.working_unreadable {
            crate::test_proof::scripts_unchanged(ctx.top, base, &[*command])?;
            continue;
        }
        if texts.base != texts.working && (texts.base.is_some() || script.bare) {
            return Err(invalid_selection(format!(
                "The selected test command `{command}` runs the script `{}` of `{}`, and the change edits that script.",
                script.name, script.file
            )));
        }
    }
    crate::test_proof::scripts_unchanged(ctx.top, base, commands)
}

/// A shell may run a repository script only when its bytes match the run base.
fn selected_shell_script(ctx: &Ctx, path: &str) -> Result<(), PackError> {
    let path = path.strip_prefix("./").unwrap_or(path);
    if path.is_empty()
        || path.starts_with('-')
        || path.contains('\\')
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || path
            .split('/')
            .any(|part| part == ".git" || part == ".adlc")
    {
        return Err(invalid_selection(
            "The selected shell script needs a relative repository path.",
        ));
    }
    let mut current = ctx.top.to_path_buf();
    for part in Path::new(path).components() {
        current.push(part);
        let metadata = std::fs::symlink_metadata(&current).map_err(|error| {
            invalid_selection(format!("Cannot inspect selected script `{path}`: {error}."))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(invalid_selection(format!(
                "The selected script `{path}` uses a symlink."
            )));
        }
    }
    let metadata = std::fs::metadata(&current).map_err(|error| {
        invalid_selection(format!("Cannot inspect selected script `{path}`: {error}."))
    })?;
    if !metadata.is_file() || metadata.len() > command::LOG_BYTES as u64 {
        return Err(invalid_selection(format!(
            "The selected script `{path}` is not a readable regular file within the size limit."
        )));
    }
    let current = std::fs::read(&current).map_err(|error| {
        invalid_selection(format!("Cannot read selected script `{path}`: {error}."))
    })?;
    let base = changes::base(ctx.run_dir)?;
    let files = changes::BaseFiles::read(ctx.top, &base, &[path])?;
    if !files.is_file(path) {
        return Err(invalid_selection(format!(
            "The selected shell script `{path}` is missing or not a regular file at the run base."
        )));
    }
    let at_base = files.bytes(path)?;
    if at_base.as_deref() != Some(current.as_slice()) {
        return Err(invalid_selection(format!(
            "The selected shell script `{path}` is missing or changed since the run base."
        )));
    }
    Ok(())
}

fn validate_selected_program(ctx: &Ctx, command: &str) -> Result<(), PackError> {
    let original = crate::command::words(command);
    if let Some((program, args)) = original.split_first() {
        let name = Path::new(program)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "env" | "busybox" | "xargs" | "nohup" | "timeout" | "sudo"
        ) || (matches!(name.as_str(), "npx" | "npm" | "pnpm" | "yarn" | "bunx")
            && args.iter().any(|arg| {
                matches!(arg.as_str(), "-c" | "--call" | "--shell-mode")
                    || arg.starts_with("--call=")
            }))
        {
            return Err(invalid_selection(
                "The selected command cannot use an indirect shell or inline command launcher.",
            ));
        }
    }
    let words = selected_runner_words(command);
    let Some((program, args)) = words.split_first() else {
        return Err(invalid_selection("The selected command has no program."));
    };
    let name = Path::new(program)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let inline = |short: &str, long: &str| {
        args.iter().any(|arg| {
            arg == short
                || arg.starts_with(short) && arg.len() > short.len()
                || arg == long
                || arg.starts_with(&format!("{long}="))
        })
    };
    if (name == "node" && (inline("-e", "--eval") || inline("-p", "--print")))
        || (name == "ruby" && inline("-e", "--eval"))
        || (name.starts_with("python") && inline("-c", "--command"))
    {
        return Err(invalid_selection(
            "A selected command cannot run inline interpreter code.",
        ));
    }
    if matches!(
        name.as_str(),
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "fish"
    ) {
        let Some(script) = args.first().filter(|arg| !arg.starts_with('-')) else {
            return Err(invalid_selection(
                "A selected shell command must name an unchanged repository script, not inline code.",
            ));
        };
        return selected_shell_script(ctx, script);
    }
    if matches!(name.as_str(), "cmd" | "powershell" | "pwsh") {
        return Err(invalid_selection(
            "The selected shell form cannot be verified as an unchanged repository script.",
        ));
    }
    Ok(())
}

/// Validate the in-memory proposal without turning a missing selection into a broad run.
fn selected_from_plan(
    ctx: &Ctx,
    plan: &crate::related_plan::Plan,
    frozen: &Record,
    deterministic: bool,
) -> Result<config::SelectedTest, PackError> {
    check_selected_tree(ctx, &plan.tree).map_err(|mut error| {
        if error.cause == Some("related-tests-stale") {
            error.kind = crate::ErrorKind::Refusal("related-tests-invalid");
            error.cause = None;
        }
        error
    })?;
    let required: Vec<String> = frozen
        .files()
        .iter()
        .filter(|file| file.sha256 != "deleted")
        .map(|file| file.path.clone())
        .collect();
    if plan.commands.is_empty() {
        return Err(invalid_selection("The related-test plan has no commands."));
    }
    parse_plan_again(plan, &required)?;
    for test in plan.commands.iter().flat_map(|command| &command.tests) {
        if !ctx.top.join(&test.path).is_file() {
            return Err(invalid_selection(format!(
                "The selected test file `{}` does not exist or is not a regular file.",
                test.path
            )));
        }
    }
    narrow_commands_only(ctx, &plan.commands, deterministic)?;
    let mut commands = plan.commands.iter();
    let first = commands.next().expect("nonempty selection checked above");
    let paths = |command: &crate::related_plan::PlannedCommand| {
        command
            .tests
            .iter()
            .map(|test| test.path.clone())
            .collect::<Vec<_>>()
    };
    Ok(config::SelectedTest {
        command: first.command.clone(),
        paths: Some(paths(first)),
        more: commands
            .map(|command| config::SelectedScope {
                command: command.command.clone(),
                paths: paths(command),
                derived: deterministic,
            })
            .collect(),
        uncovered: Vec::new(),
        partial: Vec::new(),
        derived: deterministic,
        skipped: false,
        ci_only: Vec::new(),
        config_keeps_tests: false,
    })
}

/// Parse `plan` again with the rules of a reply: its limits, its paths, its tree and the
/// frozen test files that it must list.
fn parse_plan_again(
    plan: &crate::related_plan::Plan,
    required: &[String],
) -> Result<(), PackError> {
    let commands: Vec<_> = plan
        .commands
        .iter()
        .map(|command| {
            serde_json::json!({
                "command": command.command,
                "reason": command.reason,
                "tests": command.tests.iter().map(|test| {
                    let mut value = serde_json::json!({"path": test.path});
                    if let Some(name) = &test.name {
                        value["name"] = serde_json::json!(name);
                    }
                    value
                }).collect::<Vec<_>>()
            })
        })
        .collect();
    let mut value = serde_json::json!({
        "schema": crate::related_plan::SCHEMA,
        "tree": plan.tree,
        "commands": commands,
    });
    if let Some(uncertainty) = &plan.uncertainty {
        value["uncertainty"] = serde_json::json!(uncertainty);
    }
    crate::related_plan::parse(&value.to_string(), &plan.tree, Some(required))
        .map(|_| ())
        .map_err(invalid_selection)
}

/// The words of a command with the assignments before its program marked, to compare commands.
fn command_identity(text: &str) -> Option<Vec<(String, bool)>> {
    crate::command::parse(text).ok().map(|words| {
        let mut before_program = true;
        words
            .into_iter()
            .map(|word| {
                let assignment = before_program && word.assignment_ok;
                if !assignment {
                    before_program = false;
                }
                (word.text, assignment)
            })
            .collect::<Vec<_>>()
    })
}

/// Refuse a selected command that is broad, cannot be parsed, or runs a program that the
/// selection rules refuse ("Related test selection"). With `core`, ADLC selected the
/// commands itself, so a Rust package command that runs only packages that a configured
/// command tests is not broad (contract §11.1, "Rust changes").
fn narrow_commands_only(
    ctx: &Ctx,
    commands: &[crate::related_plan::PlannedCommand],
    core: bool,
) -> Result<(), PackError> {
    let configured = config::test_commands(ctx.top, config::At::Run(ctx.run_dir))?;
    let packs = manifest::builtin()?;
    for command in commands {
        let words = command_identity(&command.command)
            .ok_or_else(|| invalid_selection("The selected command cannot be parsed."))?;
        let packages = core
            && configured.iter().any(|base| {
                crate::mutation::related::package_subset(
                    ctx.top,
                    packs,
                    base,
                    &command.command,
                    ctx.deadline,
                )
            });
        // A left-out package plan runs the whole configured command when every package can
        // reach a changed file or ADLC cannot read the packages (contract §11.1,
        // "Left-out packages").
        let whole_left_out = core
            && (command.reason == crate::related_build::LEFT_OUT_REASON
                || command.reason == crate::mutation::leave_out::EVERY_PACKAGE
                || command.reason == crate::mutation::leave_out::NO_PACKAGES)
            && configured
                .iter()
                .any(|base| command_identity(base).as_ref() == Some(&words));
        if !packages
            && !whole_left_out
            && (configured
                .iter()
                .any(|base| command_identity(base).as_ref() == Some(&words))
                || known_broad_runner(&command.command))
        {
            return Err(invalid_selection(format!(
                "The selected command `{}` is a broad test command.",
                command.command
            )));
        }
        validate_selected_program(ctx, &command.command)?;
    }
    Ok(())
}

/// Check a saved selection again before a later step runs it, with the rules of a fresh agent
/// reply: each command is narrow, its program is allowed, and a package script that it runs is
/// the script at the run base. A saved selection authorizes nothing that a reply could not.
pub(crate) fn recheck_saved_selection(
    ctx: &Ctx,
    tree: &str,
    commands: &[crate::related_plan::PlannedCommand],
    core: bool,
) -> Result<(), PackError> {
    if commands.is_empty() {
        return Err(invalid_selection("The saved selection has no commands."));
    }
    let required: Vec<String> = Record::at(ctx)?
        .files()
        .iter()
        .filter(|file| file.sha256 != "deleted")
        .map(|file| file.path.clone())
        .collect();
    let plan = crate::related_plan::Plan {
        tree: tree.to_owned(),
        commands: commands.to_vec(),
        uncertainty: None,
    };
    parse_plan_again(&plan, &required)?;
    for test in commands.iter().flat_map(|command| &command.tests) {
        if !ctx.top.join(&test.path).is_file() {
            return Err(invalid_selection(format!(
                "The selected test file `{}` does not exist or is not a regular file.",
                test.path
            )));
        }
    }
    narrow_commands_only(ctx, commands, core)?;
    let base = changes::base(ctx.run_dir)?;
    let words: Vec<&str> = commands.iter().map(|c| c.command.as_str()).collect();
    agent_selected_scripts(ctx, &base, &words)
}

/// Names the frozen Rust tests only for a pack-constructed command for one target or module.
fn selected_cargo_names(
    ctx: &Ctx,
    command: &crate::related_plan::PlannedCommand,
    path: &str,
    configured: &[String],
) -> Option<Vec<String>> {
    if command.tests.len() != 1 || command.tests[0].path != path {
        return None;
    }
    if !configured.iter().any(|base| {
        crate::test_targets::cargo_test_targets(ctx.top, base, &[path]).as_deref()
            == Some(&command.command)
    }) {
        return None;
    }
    let prefix = if crate::test_targets::cargo_target_of(path).is_some() {
        String::new()
    } else {
        format!("{}::", standalone_test_module(ctx.top, path)?.module)
    };
    let bytes = std::fs::read(ctx.top.join(path)).ok()?;
    let names = crate::test_proof::test_names(&bytes);
    (!names.is_empty()).then(|| {
        names
            .into_iter()
            .map(|name| format!("{prefix}{name}"))
            .collect()
    })
}

/// The path that Cargo's `Running` line shows for the test target of the test file `path`,
/// from the package folder, and the passing result line of each test of the file. Only a
/// file of a test target that Cargo finds by its name has them: the target file itself or a
/// standalone module of it.
fn package_cargo_names(top: &Path, path: &str) -> Option<(String, Vec<String>)> {
    let (header, prefix) = match crate::test_targets::target_of(path) {
        Some((dir, _)) => {
            let manifest = std::fs::read_to_string(top.join(dir).join("Cargo.toml")).ok()?;
            if crate::test_targets::names_test_targets(&manifest) {
                return None;
            }
            crate::test_targets::manifest_package(&manifest)?;
            let header = match dir {
                "" => path,
                dir => path.strip_prefix(dir)?.strip_prefix('/')?,
            };
            (header.to_string(), String::new())
        }
        None => {
            let module = standalone_test_module(top, path)?;
            (
                format!("tests/{}/main.rs", module.target),
                format!("{}::", module.module),
            )
        }
    };
    let names = crate::test_proof::test_names(&std::fs::read(top.join(path)).ok()?);
    (!names.is_empty()).then(|| {
        let names = names
            .into_iter()
            .map(|name| format!("test {prefix}{name} ... ok"))
            .collect();
        (header, names)
    })
}

/// Whether the output `lines` of a package command show each line of `names` under the one
/// `Running <header>` section of that test target. Two sections of that name, as from two
/// packages, prove nothing.
fn package_output_lists(lines: &[String], header: &str, names: &[String]) -> bool {
    let start = |line: &str| {
        let line = line.trim();
        line.starts_with("Running ") || line.starts_with("Doc-tests ")
    };
    let ours = |line: &str| {
        line.trim().strip_prefix("Running ").is_some_and(|rest| {
            rest.strip_prefix(header)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(" ("))
        })
    };
    let mut sections = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| ours(line))
        .map(|(index, _)| index);
    let (Some(at), None) = (sections.next(), sections.next()) else {
        return false;
    };
    let section: Vec<&str> = lines[at + 1..]
        .iter()
        .take_while(|line| !start(line))
        .map(|line| line.trim_end())
        .collect();
    names.iter().all(|name| section.contains(&name.as_str()))
}

/// The passing log of selected build command `index`: the `-full` log when a flaky rerun ran
/// the whole command once more after the first run, else the first run's log.
fn selected_build_log(ctx: &Ctx, index: usize) -> Option<Vec<u8>> {
    let id = command_id("test", index);
    let first = log_path(ctx, "build", &id);
    let whole = log_path(ctx, "build", &format!("{id}-full"));
    let written = |path: &Path| path.metadata().and_then(|meta| meta.modified()).ok();
    let path = if written(&whole).is_some_and(|w| Some(w) >= written(&first)) {
        whole
    } else {
        first
    };
    std::fs::read(path)
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
}

fn prove_selected_cargo(
    ctx: &Ctx,
    plan: &crate::related_plan::Plan,
    frozen: &Record,
    counts: &[crate::related_results::Count],
    core: bool,
) -> Result<BTreeSet<String>, PackError> {
    let configured = config::test_commands(ctx.top, config::At::Run(ctx.run_dir))?;
    let mut proven = BTreeSet::new();
    for file in frozen
        .files()
        .iter()
        .filter(|file| file.sha256 != "deleted")
    {
        let covering: Vec<_> = plan
            .commands
            .iter()
            .enumerate()
            .filter(|(_, command)| command.tests.iter().any(|test| test.path == file.path))
            .collect();
        let [(index, command)] = covering.as_slice() else {
            continue;
        };
        if !matches!(
            counts.get(*index),
            Some(crate::related_results::Count::KnownPositive(_))
        ) || crate::command::words(&command.command)
            .iter()
            .any(|word| matches!(word.as_str(), "-q" | "--quiet"))
            || !matches!(crate::command::cargo_test_wrapper(), Ok(None))
        {
            continue;
        }
        // A package command of "Rust changes" runs many targets. Its output proves the file
        // only under the file's own target, and a missing line leaves the file unproven.
        if core && command.reason == PACKAGE_REASON {
            let Some((header, names)) = package_cargo_names(ctx.top, &file.path) else {
                continue;
            };
            let Some(log) = selected_build_log(ctx, *index) else {
                continue;
            };
            let lines: Vec<String> = String::from_utf8_lossy(&log)
                .lines()
                .map(crate::mutation::test_report::strip_csi)
                .collect();
            if package_output_lists(&lines, &header, &names) {
                proven.insert(file.path.clone());
            }
            continue;
        }
        let Some(names) = selected_cargo_names(ctx, command, &file.path, &configured) else {
            continue;
        };
        let Some(log) = selected_build_log(ctx, *index) else {
            continue;
        };
        let log = String::from_utf8_lossy(&log);
        let lines: Vec<String> = log
            .lines()
            .map(crate::mutation::test_report::strip_csi)
            .collect();
        if !lines.iter().any(|line| {
            line.starts_with("test ")
                && (line.ends_with(" ... ok") || line.ends_with(" ... ignored"))
        }) {
            continue;
        }
        for name in names {
            let expected = format!("test {name} ... ok");
            if !lines.iter().any(|line| line.trim_end() == expected) {
                return Err(selection_error(format!(
                    "The selected command did not report frozen test `{name}` as passing in `{}`.",
                    file.path
                )));
            }
        }
        proven.insert(file.path.clone());
    }
    Ok(proven)
}

/// Read fresh, parseable results without following a symlink. Anything else is unknown,
/// not evidence that a test did or did not run.
fn selected_result_cases(path: &Path, format: &str) -> Option<Vec<crate::test_results::Case>> {
    use std::io::Read;
    let before = std::fs::symlink_metadata(path).ok()?;
    if !before.file_type().is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let after = file.metadata().ok()?;
    if !after.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return None;
        }
    }
    let start = std::fs::metadata(path.with_extension("start"))
        .ok()?
        .modified()
        .ok()?;
    if after.modified().ok()? < start {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(command::LOG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() >= command::LOG_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    crate::test_results::read(format, text).ok()
}

fn mark_related_verified(
    ctx: &Ctx,
    step: &str,
    plan: &crate::related_plan::Plan,
    proven: &BTreeSet<String>,
    core: bool,
) -> Result<(), PackError> {
    let configured = config::test_commands(ctx.top, config::At::Run(ctx.run_dir))?;
    let mut records = CHECKED_RELATED_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((_, saved_step, _, value)) =
        records.iter_mut().find(|(dir, _, _, _)| dir == ctx.run_dir)
    else {
        return Ok(());
    };
    if saved_step != step {
        return Ok(());
    }
    for (index, command) in plan.commands.iter().enumerate() {
        if command.tests.is_empty()
            || command.tests.iter().any(|test| {
                test.name.is_some()
                    || !proven.contains(&test.path)
                    || plan
                        .commands
                        .iter()
                        .filter(|other| other.tests.iter().any(|other| other.path == test.path))
                        .count()
                        != 1
            })
        {
            continue;
        }
        let paths: Vec<&str> = command
            .tests
            .iter()
            .map(|test| test.path.as_str())
            .collect();
        let files: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
        // ADLC made the package commands of its own plan in this step.
        let constructed = (core && command.reason == PACKAGE_REASON)
            || configured.iter().any(|base| {
                crate::test_targets::cargo_test_targets(ctx.top, base, &paths).as_deref()
                    == Some(&command.command)
                    || crate::test_targets::js_test_targets(ctx.top, base, &paths).as_deref()
                        == Some(&command.command)
                    || crate::related_cargo::nextest_targets(ctx.top, base, &files)
                        .is_some_and(|commands| commands == [command.command.clone()])
                    || crate::related_runners::with_test_files_in(ctx.top, base, &files).as_deref()
                        == Some(&command.command)
                    || crate::test_runner::with_test_files(base, &files).as_deref()
                        == Some(&command.command)
                    || crate::related_runners::with_minitest_files(base, &files)
                        .is_some_and(|commands| commands == [command.command.clone()])
            });
        if constructed {
            value["commands"][index]["verified"] = serde_json::json!(true);
        }
    }
    Ok(())
}

/// Use complete result sets for each frozen path. A missing or unreadable result from any
/// command covering that path leaves it unverified; it cannot prove absence.
fn prove_selected_results(
    ctx: &Ctx,
    plan: &crate::related_plan::Plan,
    frozen: &Record,
    needed: &[(String, String)],
    runner: &crate::test_runner::Plan,
    result_files: &[Option<PathBuf>],
    asked: &[Option<(String, PathBuf, crate::test_runner::Ask)>],
) -> Result<BTreeSet<String>, PackError> {
    let covering = |path: &str| -> Vec<usize> {
        plan.commands
            .iter()
            .enumerate()
            .filter(|(_, command)| command.tests.iter().any(|test| test.path == path))
            .map(|(index, _)| index)
            .collect()
    };
    let mut proven = BTreeSet::new();
    for (path, format) in needed {
        let indices = covering(path);
        let mut cases = Vec::new();
        let mut complete = !indices.is_empty();
        for index in indices {
            let found = result_files
                .get(index)
                .and_then(Option::as_ref)
                .filter(|_| asked.get(index).is_some_and(Option::is_none))
                .and_then(|file| selected_result_cases(file, format));
            if let Some(found) = found {
                cases.extend(found);
            } else {
                complete = false;
            }
        }
        if !complete {
            continue;
        }
        let problems = crate::test_results::check(ctx.top, std::slice::from_ref(path), &cases);
        if !problems.is_empty() {
            return Err(selection_error(format!(
                "The selected test results show that frozen tests did not run or pass:\n- {}",
                problems.join("\n- ")
            ))
            .with_cause("test-failed"));
        }
        proven.insert(path.clone());
    }
    for required in &runner.required {
        let indices = covering(&required.path);
        if indices.is_empty() || indices.iter().any(|index| !required.runs.contains(index)) {
            continue;
        }
        if indices.iter().any(|index| {
            asked
                .get(*index)
                .and_then(Option::as_ref)
                .is_none_or(|(_, file, ask)| selected_result_cases(file, &ask.format).is_none())
        }) {
            continue;
        }
        let isolated: Vec<_> = asked
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                if indices.contains(&index) {
                    entry.clone()
                } else {
                    None
                }
            })
            .collect();
        match prove_runner(
            ctx.top,
            frozen.frozen(),
            std::slice::from_ref(required),
            &isolated,
        ) {
            Ok(()) => {
                proven.insert(required.path.clone());
            }
            Err(error) => {
                let text = error.message.to_ascii_lowercase();
                let unknown = [
                    "cannot read",
                    "no results file",
                    "older than",
                    "not utf-8",
                    "not a path inside",
                    "not a regular file",
                    "symlink",
                    "not the results of this run",
                ]
                .iter()
                .any(|part| text.contains(part));
                if !unknown {
                    return Err(error);
                }
            }
        }
    }
    Ok(proven)
}

/// Keep unproven-test evidence when a selected command has no proof for a frozen test.
fn mark_selected_custom_unproven(
    selected: &crate::related_plan::Plan,
    frozen: &Record,
    packs: &[manifest::Pack],
    proven: &BTreeSet<String>,
    runner: &mut crate::test_runner::Plan,
) {
    for file in frozen.files().iter().filter(|file| {
        file.sha256 != "deleted"
            && (packs.iter().any(|pack| pack.is_test(&file.path))
                || crate::test_modules::rule_for(&file.path).is_some())
    }) {
        if proven.contains(&file.path) {
            continue;
        }
        let covering: Vec<_> = selected
            .commands
            .iter()
            .filter(|command| command.tests.iter().any(|test| test.path == file.path))
            .collect();
        if covering.is_empty() {
            continue;
        }
        if !runner.unproven.files.contains(&file.path) {
            runner.unproven.files.push(file.path.clone());
        }
        for command in covering {
            if !runner.unproven.commands.contains(&command.command) {
                runner.unproven.commands.push(command.command.clone());
            }
        }
    }
    runner.unproven.files.sort();
    runner.unproven.files.dedup();
}

fn related_tests_needed() -> PackError {
    let mut error = PackError::new(
        "ADLC cannot select related tests deterministically for this change.",
        "Investigate the related tests and return a selected plan for the current tree. Do not run a broad fallback or ask the owner to classify the tests.",
    );
    error.kind = crate::ErrorKind::Refusal("related-tests-needed");
    error
}

/// The commands that the pack makes from the configured command `base` for exactly the
/// test files `covered`, each with the files that it covers, or `None` (contract §11.1,
/// "Supported narrowing"). A Cargo command also keeps only the packages that own the files,
/// so it builds only their targets. Cargo commands split when their targets need different
/// filters, because one libtest filter applies to every test binary.
pub(crate) fn narrowed_commands_for(
    top: &Path,
    base: &str,
    covered: &[String],
) -> Option<Vec<(String, Vec<String>)>> {
    let paths: Vec<&str> = covered.iter().map(String::as_str).collect();
    let before = |_: &str| None;
    if let Some(scopes) = crate::test_targets::cargo_commands_at(top, base, &paths, &before) {
        return Some(
            scopes
                .into_iter()
                .map(|scope| (scope.command, scope.files))
                .collect(),
        );
    }
    let command = crate::test_targets::js_test_targets(top, base, &paths)
        .or_else(|| crate::related_runners::with_test_files_in(top, base, covered))
        .or_else(|| crate::test_runner::with_test_files(base, covered))
        .or_else(|| {
            crate::related_cargo::nextest_targets(top, base, covered)
                .or_else(|| crate::related_runners::with_minitest_files(base, covered))
                .filter(|commands| commands.len() == 1)
                .and_then(|commands| commands.into_iter().next())
        })?;
    Some(vec![(command, covered.to_vec())])
}

/// The one command that the pack makes from the configured command `base` for exactly the
/// test files `covered`, or `None` when the pack cannot narrow them to one command.
pub(crate) fn narrowed_for(top: &Path, base: &str, covered: &[String]) -> Option<String> {
    let mut commands = narrowed_commands_for(top, base, covered)?;
    (commands.len() == 1).then(|| commands.remove(0).0)
}

/// ADLC's plan and the configured commands that it runs whole (contract §11.1, "A plan that
/// leaves out no test").
pub(crate) struct CorePlan {
    pub plan: crate::related_plan::Plan,
    pub whole: Vec<String>,
}

/// Select only changed test files when every configured scope can be narrowed safely.
/// The cause of the error that a selection returns when its `"auto"` time budget is spent.
const SELECTION_BUDGET_CAUSE: &str = "selection-budget";

fn selection_budget_error() -> PackError {
    PackError::new(
        "Selecting the related tests took longer than 1 s.",
        "Run the configured test commands, or leave mutation on to select related tests later.",
    )
    .with_cause(SELECTION_BUDGET_CAUSE)
}

/// Whether the changed path is a document that carries no test of a pack.
fn is_document(path: &str) -> bool {
    let extension = Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(extension.as_str(), "md" | "mdx" | "rst" | "txt" | "adoc")
}

/// Whether `path` is a file whose change asks for a plan, such as a manifest or a runner
/// config, by the build-file globs of the built-in packs.
fn is_build_file(packs: &[crate::manifest::Pack], path: &str) -> bool {
    packs.iter().any(|pack| {
        pack.mutation.related.iter().any(|form| {
            form.dependents.as_ref().is_some_and(|dependents| {
                adlc_paths::glob::any_match(&dependents.build_files, path)
            }) || form
                .build
                .as_ref()
                .is_some_and(|build| adlc_paths::glob::any_match(&build.build_files, path))
        })
    })
}

fn deterministic_related_plan(
    ctx: &Ctx,
    changed: &[String],
    frozen: &Record,
    quick: bool,
) -> Result<CorePlan, PackError> {
    if crate::auto_selection::budget_expired() {
        return Err(selection_budget_error());
    }
    let data = test_data_at_run_base(ctx)?;
    let packs = data.with_tests(manifest::builtin()?);
    let packs = packs.as_ref();
    let mut files: Vec<String> = changed
        .iter()
        .filter(|path| !path.starts_with(".adlc/changes/"))
        .cloned()
        .collect();
    if files.is_empty() {
        return Err(related_tests_needed());
    }
    let tests_only = files.iter().all(|path| {
        ctx.top.join(path).is_file() && crate::test_data::is_test_or_data(packs, &data, path)
    });
    for file in frozen.files() {
        if file.sha256 != "deleted" && !files.contains(&file.path) {
            files.push(file.path.clone());
        }
    }
    // A test change that the pack cannot narrow, such as a shared support module, can still
    // run its whole Rust packages.
    let (commands, whole) = match tests_only.then(|| narrowed_test_commands(ctx, &files)) {
        Some(Ok(commands)) => (commands, Vec::new()),
        _ => {
            let required: Vec<String> = frozen
                .files()
                .iter()
                .filter(|file| file.sha256 != "deleted")
                .map(|file| file.path.clone())
                .collect();
            package_test_commands(ctx, packs, &data, &files, &required, quick)?
        }
    };
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|error| PackError::new(error.message, error.next))?
        .git_tree;
    Ok(CorePlan {
        plan: crate::related_plan::Plan {
            tree,
            commands,
            uncertainty: None,
        },
        whole,
    })
}

/// The plan that `build` would select itself for the change now, with the tests that reach a
/// changed file at run time, or why there is none (contract §11.1, "One selection per tree").
pub(crate) fn select_related_again(ctx: &Ctx) -> Result<crate::related_plan::Plan, PackError> {
    let changed =
        changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &changes::base(ctx.run_dir)?)?;
    let frozen = Record::at_with(ctx, Some(&changed.paths))?;
    let plan = deterministic_related_plan(ctx, &changed.paths, &frozen, false)?.plan;
    with_run_time_reach(ctx, &plan, &changed.paths).map(|(plan, _)| plan)
}

/// The mode that `resolve_auto` chose for a `build` check.
enum Resolved {
    Related {
        plan: crate::related_plan::Plan,
        gaps: Option<serde_json::Value>,
        selected: config::SelectedTest,
    },
    Configured {
        fallback: crate::auto_selection::Fallback,
        keep: Option<crate::related_plan::Plan>,
    },
}

/// Resolve `test.selection: "auto"` for a `build` check (contract §11.1, "Automatic test
/// selection"), stopping as early as each row allows.
fn resolve_auto(ctx: &Ctx, scope_paths: &[String], frozen: &Record) -> Result<Resolved, PackError> {
    let started = adlc_base::clock::now();
    let resolved = resolve_auto_inner(ctx, scope_paths, frozen)?;
    let mode = match &resolved {
        Resolved::Related { .. } => crate::auto_selection::Mode::Related,
        Resolved::Configured { fallback, .. } => crate::auto_selection::Mode::Configured(*fallback),
    };
    let ms = u64::try_from(adlc_base::clock::since(started).as_millis()).unwrap_or(u64::MAX);
    crate::trace::test_selection(mode.id(), mode.reason(), ms);
    Ok(resolved)
}

fn resolve_auto_inner(
    ctx: &Ctx,
    scope_paths: &[String],
    frozen: &Record,
) -> Result<Resolved, PackError> {
    use crate::auto_selection::{Facts, Fallback, Mode, PlanFacts, decide};
    if config::ci_checks(ctx.top, config::At::Run(ctx.run_dir))?.is_some() {
        return Ok(Resolved::Configured {
            fallback: Fallback::BroadCi,
            keep: None,
        });
    }
    let configured = selected_for_build(ctx, scope_paths, frozen)?;
    let commands = configured.commands();
    let run_base = changes::base(ctx.run_dir)?;
    if commands.iter().any(|command| {
        crate::auto_selection::affected_runner(ctx.top, &run_base, command).is_some()
    }) {
        return Ok(Resolved::Configured {
            fallback: Fallback::AffectedRunner,
            keep: None,
        });
    }
    let changed: Vec<String> = scope_paths
        .iter()
        .filter(|path| !path.starts_with(".adlc/changes/"))
        .cloned()
        .collect();
    if changed.is_empty() || changed.iter().all(|path| is_document(path)) {
        return Ok(Resolved::Configured {
            fallback: Fallback::CoreCannotSelect,
            keep: None,
        });
    }
    let packs = manifest::builtin()?;
    if changed.iter().any(|path| {
        path.starts_with(".adlc/") || path.starts_with(".config/") || is_build_file(packs, path)
    }) {
        return Ok(Resolved::Configured {
            fallback: Fallback::CoreCannotSelect,
            keep: None,
        });
    }
    if commands.len() > crate::auto_selection::MAX_COMMANDS {
        return Ok(Resolved::Configured {
            fallback: Fallback::TooManyCommands,
            keep: None,
        });
    }
    let _budget = crate::auto_selection::BudgetGuard::start();
    let core = match deterministic_related_plan(ctx, scope_paths, frozen, true) {
        Ok(core) => core,
        Err(error)
            if error.cause == Some(SELECTION_BUDGET_CAUSE)
                || crate::auto_selection::budget_expired() =>
        {
            return Ok(Resolved::Configured {
                fallback: Fallback::SelectionBudget,
                keep: None,
            });
        }
        Err(error) if error.kind == crate::ErrorKind::Refusal("related-tests-needed") => {
            return Ok(Resolved::Configured {
                fallback: Fallback::CoreCannotSelect,
                keep: None,
            });
        }
        Err(error) => return Err(error),
    };
    if crate::auto_selection::budget_expired() {
        return Ok(Resolved::Configured {
            fallback: Fallback::SelectionBudget,
            keep: None,
        });
    }
    let mut facts = Facts {
        ci: false,
        affected: false,
        plan: Some(PlanFacts {
            leaves_out_nothing: crate::auto_selection::leaves_out_nothing(
                &commands,
                &core.plan,
                &core.whole,
            ),
            commands: core.plan.commands.len(),
            after_scan: None,
            accepted: true,
        }),
    };
    if let Mode::Configured(fallback) = decide(&facts) {
        let keep = (fallback == Fallback::LeavesOutNothing).then_some(core.plan);
        return Ok(Resolved::Configured { fallback, keep });
    }
    let (plan, gaps) = match with_run_time_reach(ctx, &core.plan, scope_paths) {
        Ok(found) => found,
        Err(error)
            if error.cause == Some(SELECTION_BUDGET_CAUSE)
                || crate::auto_selection::budget_expired() =>
        {
            return Ok(Resolved::Configured {
                fallback: Fallback::SelectionBudget,
                keep: None,
            });
        }
        Err(error) => return Err(error),
    };
    if crate::auto_selection::budget_expired() {
        return Ok(Resolved::Configured {
            fallback: Fallback::SelectionBudget,
            keep: None,
        });
    }
    if plan.commands.len() > crate::auto_selection::MAX_COMMANDS {
        return Ok(Resolved::Configured {
            fallback: Fallback::TooManyCommands,
            keep: None,
        });
    }
    let selected = selected_from_plan(ctx, &plan, frozen, true);
    if let Some(plan_facts) = facts.plan.as_mut() {
        plan_facts.after_scan = Some(plan.commands.len());
        plan_facts.accepted = selected.is_ok();
    }
    match decide(&facts) {
        Mode::Configured(fallback) => Ok(Resolved::Configured {
            fallback,
            keep: None,
        }),
        Mode::Related => Ok(Resolved::Related {
            plan,
            gaps,
            selected: selected.expect("an accepted plan"),
        }),
    }
}

/// The reason of a command that ADLC selects for changed Rust source files.
const PACKAGE_REASON: &str = "changed Rust packages and the tested packages that depend on them";

/// For each selected configured command, the one command that runs every test of it that can
/// reach the changed Rust files `files`: their packages and the tested packages that depend on
/// them (contract §11.1, "Rust changes"). Each command lists the test files that its scope
/// covers: test and test data files, and the files of test-first in `required`, such as a
/// source file whose inline test module test-first changed. Any file or command that the pack cannot resolve gives
/// [`related_tests_needed`].
fn package_test_commands(
    ctx: &Ctx,
    packs: &[crate::manifest::Pack],
    data: &crate::test_data::TestData,
    files: &[String],
    required: &[String],
    quick: bool,
) -> Result<(Vec<crate::related_plan::PlannedCommand>, Vec<String>), PackError> {
    let selected = selected_test(ctx.top, ctx.run_dir, files)?;
    let derived: Vec<&str> = selected
        .derived
        .then_some(selected.command.as_str())
        .into_iter()
        .chain(
            selected
                .more
                .iter()
                .filter(|scope| scope.derived)
                .map(|scope| scope.command.as_str()),
        )
        .collect();
    let mut commands: Vec<crate::related_plan::PlannedCommand> = Vec::new();
    let mut whole: Vec<String> = Vec::new();
    let mut masked = crate::related_data::Masked::default();
    for (base, scope) in selected.runs() {
        if crate::auto_selection::budget_expired() {
            return Err(selection_budget_error());
        }
        let covered: Vec<String> = files
            .iter()
            .filter(|path| {
                scope.as_ref().is_none_or(|patterns| {
                    patterns
                        .iter()
                        .any(|pattern| adlc_paths::glob::matches(pattern, path))
                })
            })
            .cloned()
            .collect();
        if covered.is_empty() {
            return Err(related_tests_needed());
        }
        // A command whose pack has no package form can still run the tests that its runner
        // relates to the changed files ("Runner-related changes").
        let (command, reason) = match crate::mutation::related::package_command(
            ctx.top,
            packs,
            base,
            &covered,
            ctx.deadline,
            &mut masked,
            quick,
        ) {
            Ok(selection) => {
                if let Some(every) = selection.as_ref().and_then(|found| found.every) {
                    crate::trace::every_package(every.id());
                    whole.push(base.to_owned());
                }
                (selection.map(|found| found.command), PACKAGE_REASON)
            }
            Err(crate::related_data::SELECTION_BUDGET_WHY)
                if crate::auto_selection::budget_expired() =>
            {
                return Err(selection_budget_error());
            }
            Err(_) if crate::auto_selection::budget_expired() => {
                return Err(selection_budget_error());
            }
            Err(_) => {
                let run_base = changes::base(ctx.run_dir)?;
                let related = |from: &str| {
                    crate::related_build::build_command(ctx.top, &run_base, packs, from, &covered)
                };
                // ADLC derives a scope from `test.command`, so a derived scope relates its
                // files through that command (contract §11, "Scoped test commands").
                let (command, reason) = match related(base) {
                    Ok(found) => found,
                    Err(_) if derived.contains(&base) => {
                        let configured =
                            config::test_command(ctx.top, config::At::Run(ctx.run_dir))?
                                .ok_or_else(related_tests_needed)?;
                        related(&configured).map_err(|_| related_tests_needed())?
                    }
                    Err(_) => return Err(related_tests_needed()),
                };
                if crate::related_plan::same_words(&command, base) {
                    whole.push(base.to_owned());
                }
                (Some(command), reason)
            }
        };
        let tests: Vec<_> = covered
            .into_iter()
            .filter(|path| {
                ctx.top.join(path).is_file()
                    && (required.contains(path)
                        || crate::test_data::is_test_or_data(packs, data, path))
            })
            .map(|path| crate::related_plan::PlannedTest { path, name: None })
            .collect();
        // No test of this command can reach the files, such as a document that no test reads.
        // A test file that it covers still needs a command.
        let Some(command) = command else {
            if tests.is_empty() {
                continue;
            }
            return Err(related_tests_needed());
        };
        match commands.iter_mut().find(|kept| kept.command == command) {
            Some(kept) => {
                for test in tests {
                    if !kept.tests.contains(&test) {
                        kept.tests.push(test);
                    }
                }
            }
            None => commands.push(crate::related_plan::PlannedCommand {
                command,
                reason: reason.into(),
                tests,
            }),
        }
    }
    if commands.is_empty() {
        return Err(related_tests_needed());
    }
    Ok((commands, whole))
}

/// The pack's narrowed form of each selected configured command for the test files `files`,
/// with the reason `changed tests only`. A file or command that the pack cannot narrow gives
/// [`related_tests_needed`].
pub(crate) fn narrowed_test_commands(
    ctx: &Ctx,
    files: &[String],
) -> Result<Vec<crate::related_plan::PlannedCommand>, PackError> {
    narrowed_test_commands_with(ctx, files, &[])
}

/// [`narrowed_test_commands`], with each Cargo test harness of `harnesses` narrowed as the
/// test module files that it added (contract §11.1, "One selection per tree"). Each entry is
/// the harness path and its added module files. The commands still list the files `files`.
pub(crate) fn narrowed_test_commands_with(
    ctx: &Ctx,
    files: &[String],
    harnesses: &[(String, Vec<String>)],
) -> Result<Vec<crate::related_plan::PlannedCommand>, PackError> {
    let selected = selected_test(ctx.top, ctx.run_dir, files)?;
    let mut commands = Vec::new();
    for (base, scope) in selected.runs() {
        let covered: Vec<String> = files
            .iter()
            .filter(|path| {
                scope.as_ref().is_none_or(|patterns| {
                    patterns
                        .iter()
                        .any(|pattern| adlc_paths::glob::matches(pattern, path))
                })
            })
            .cloned()
            .collect();
        if covered.is_empty() {
            return Err(related_tests_needed());
        }
        let mut narrowing: Vec<String> = Vec::new();
        let mut sources: Vec<(String, Vec<String>)> = Vec::new();
        for path in &covered {
            let modules = harnesses
                .iter()
                .find(|(harness, _)| harness == path)
                .map_or_else(|| vec![path.clone()], |(_, modules)| modules.clone());
            sources.push((path.clone(), modules.clone()));
            for file in modules {
                if !narrowing.contains(&file) {
                    narrowing.push(file);
                }
            }
        }
        let narrowed =
            narrowed_commands_for(ctx.top, base, &narrowing).ok_or_else(related_tests_needed)?;
        let split = narrowed.len() > 1;
        for (command, files) in narrowed {
            let tests: Vec<String> = if split {
                sources
                    .iter()
                    .filter(|(_, modules)| modules.iter().any(|module| files.contains(module)))
                    .map(|(path, _)| path.clone())
                    .collect()
            } else {
                covered.clone()
            };
            if tests.is_empty() {
                return Err(related_tests_needed());
            }
            commands.push(crate::related_plan::PlannedCommand {
                command,
                reason: "changed tests only".into(),
                tests: tests
                    .into_iter()
                    .map(|path| crate::related_plan::PlannedTest { path, name: None })
                    .collect(),
            });
        }
    }
    Ok(commands)
}

/// The reason of a command that ADLC adds for a test that may reach a changed file through
/// a path built at run time.
const RUN_TIME_REASON: &str =
    "a test that may reach a changed file through a path built at run time";
/// The most test files that ADLC adds to one plan for paths built at run time.
const MAX_RUN_TIME_ADDED: usize = 32;
/// The most missed test files that the record names one by one.
const MAX_RUN_TIME_MISSED: usize = 20;

/// `plan` with each test that may reach one of the changed files `changed` through a path
/// built at run time, and that no command runs (contract §11.1, "Paths built at run time").
/// Such a test joins the plan as the pack's narrowed form of its configured command. A test
/// that ADLC cannot add, and a scan that stopped at a limit, give the `runTimePathGaps`
/// value of the record. Without a gap the value is `None`.
fn with_run_time_reach(
    ctx: &Ctx,
    plan: &crate::related_plan::Plan,
    changed: &[String],
) -> Result<(crate::related_plan::Plan, Option<serde_json::Value>), PackError> {
    let packs = manifest::builtin()?;
    // A test file that the plan lists runs. Another test that reads its source at run time
    // is no test of the change, so the scan looks only for the other changed files.
    let changed: Vec<String> = changed
        .iter()
        .filter(|path| {
            !(packs.iter().any(|pack| pack.is_test(path))
                && plan
                    .commands
                    .iter()
                    .any(|command| command.tests.iter().any(|test| &test.path == *path)))
        })
        .cloned()
        .collect();
    if crate::auto_selection::budget_expired() {
        return Err(selection_budget_error());
    }
    let found = crate::related_reach::scan(ctx.top, packs, &changed);
    if found.timed_out || crate::auto_selection::budget_expired() {
        return Err(selection_budget_error());
    }
    let mut plan = plan.clone();
    let base = changes::base(ctx.run_dir)?;
    let mut missed = Vec::new();
    let mut added = 0;
    for reach in found.reaches {
        if crate::auto_selection::budget_expired() {
            return Err(selection_budget_error());
        }
        if crate::related_reach::selects(ctx.top, &plan, &reach.test) {
            continue;
        }
        let command = (added < MAX_RUN_TIME_ADDED)
            .then(|| narrowed_test_commands(ctx, std::slice::from_ref(&reach.test)).ok())
            .flatten()
            .and_then(|commands| match commands.as_slice() {
                [one] => Some(one.command.clone()),
                _ => None,
            })
            .filter(|command| {
                let planned = crate::related_plan::PlannedCommand {
                    command: command.clone(),
                    reason: RUN_TIME_REASON.into(),
                    tests: Vec::new(),
                };
                narrow_commands_only(ctx, &[planned], false).is_ok()
                    && agent_selected_scripts(ctx, &base, &[command.as_str()]).is_ok()
            });
        let test = crate::related_plan::PlannedTest {
            path: reach.test.clone(),
            name: None,
        };
        let full = plan.commands.len() >= crate::related_plan::MAX_COMMANDS;
        match command {
            Some(command) => match plan
                .commands
                .iter_mut()
                .find(|kept| kept.command == command)
            {
                Some(kept) => {
                    added += 1;
                    if !kept.tests.contains(&test) {
                        kept.tests.push(test);
                    }
                }
                None if !full => {
                    added += 1;
                    plan.commands.push(crate::related_plan::PlannedCommand {
                        command,
                        reason: RUN_TIME_REASON.into(),
                        tests: vec![test],
                    });
                }
                None => missed.push(reach),
            },
            None => missed.push(reach),
        }
    }
    // A test that the scan could not read may reach any changed file. The plan misses nothing
    // from it when a command runs it.
    let unread = found
        .unread
        .iter()
        .any(|test| !crate::related_reach::selects(ctx.top, &plan, test));
    let incomplete = found.cap_reached || unread;
    let gaps = (!missed.is_empty() || incomplete || found.scan_error).then(|| {
        serde_json::json!({
            "count": missed.len(),
            "missed": missed
                .iter()
                .take(MAX_RUN_TIME_MISSED)
                .map(|reach| serde_json::json!({"test": reach.test, "changed": reach.changed}))
                .collect::<Vec<_>>(),
            "capReached": incomplete,
            "scanError": found.scan_error,
        })
    });
    Ok((plan, gaps))
}

fn build_checked<'a>(
    ctx: &Ctx<'a>,
    step: &str,
    _full: bool,
    plan: Option<&crate::related_plan::Plan>,
) -> Result<
    (
        serde_json::Value,
        changes::ChangeSnapshot<'a>,
        Option<PackError>,
    ),
    PackError,
> {
    let before_base = changes::base(ctx.run_dir)?;
    crate::static_overlap::clear_reused(ctx.run_dir)?;
    crate::test_overlap::clear_reused(ctx.run_dir)?;
    let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &before_base)?;
    // A feedback round selects tests from its own change. Without a round baseline, or
    // without `broadTests: "ci"` in the config, this is the whole run's change.
    let scope_paths = match &ctx.round_base {
        Some(base) => changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, base)?.paths,
        None => changed.paths.clone(),
    };
    let frozen = Record::at_with(ctx, Some(&changed.paths))?;
    let setting = config::test_selection(ctx.top, config::At::Run(ctx.run_dir))?;
    let mut auto_mode = None;
    let mut keep = None;
    let mut resolved_reach = None;
    let mut resolved_selected = None;
    let generated = match (plan, setting) {
        (Some(_), _) | (None, config::TestSelection::Configured) => None,
        (None, config::TestSelection::Related) => {
            selected_scope(ctx.run_dir, None);
            Some(deterministic_related_plan(ctx, &scope_paths, &frozen, false)?.plan)
        }
        (None, config::TestSelection::Auto) => match resolve_auto(ctx, &scope_paths, &frozen)? {
            Resolved::Related {
                plan,
                gaps,
                selected,
            } => {
                selected_scope(ctx.run_dir, None);
                auto_mode = Some(crate::auto_selection::Mode::Related);
                resolved_reach = Some(gaps);
                resolved_selected = Some(selected);
                Some(plan)
            }
            Resolved::Configured {
                fallback,
                keep: kept,
            } => {
                clear_selected_scope(ctx.run_dir);
                auto_mode = Some(crate::auto_selection::Mode::Configured(fallback));
                keep = kept;
                None
            }
        },
    };
    if let Some(mode) = auto_mode {
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .map_err(|error| PackError::new(error.message, error.next))?
            .git_tree;
        remember_test_selection(ctx.run_dir, step, &tree, mode);
    }
    let plan = plan.or(generated.as_ref());
    // A test that reaches a changed file through a path built at run time joins the plan,
    // or the record says that the plan may miss it ("Paths built at run time").
    let reach = if resolved_reach.is_some() {
        None
    } else {
        match plan {
            Some(plan) => Some(with_run_time_reach(ctx, plan, &scope_paths)?),
            None => None,
        }
    };
    let plan = if resolved_reach.is_some() {
        plan
    } else {
        reach.as_ref().map(|(plan, _)| plan)
    };
    let gaps = if resolved_reach.is_some() {
        resolved_reach.flatten()
    } else {
        reach.as_ref().and_then(|(_, gaps)| gaps.clone())
    };
    // A command that edits the tests it runs cannot prove them.
    let watched = test_record::freeze(ctx.top, &frozen.existing_paths(ctx.top))?;
    let mut selected = if let Some(selected) = resolved_selected {
        selected
    } else if let Some(plan) = plan {
        selected_from_plan(ctx, plan, &frozen, generated.is_some()).map_err(|error| {
            if generated.is_some() {
                related_tests_needed()
            } else {
                error
            }
        })?
    } else {
        let selected = selected_for_build(ctx, &scope_paths, &frozen)?;
        narrow_for_ci(ctx, selected, &scope_paths, &frozen)?
    };
    // A whole-suite configured command gets a complete report from its first run.
    add_upfront_no_fail_fast(ctx, config::At::Run(ctx.run_dir), &mut selected)?;
    let _ = std::fs::remove_file(ctx.run_dir.join(CHECK_RESULTS_FILE));
    // The script behind a test command must be the script at the run base.
    let base = changes::base(ctx.run_dir)?;
    if plan.is_some() && generated.is_none() {
        agent_selected_scripts(ctx, &base, &selected.commands())?;
    } else {
        crate::test_proof::scripts_unchanged(ctx.top, &base, &selected.commands())?;
    }
    crate::mutation::build_baseline::clear(ctx.run_dir);
    crate::related_selection::clear(ctx.run_dir);
    // Frozen tests whose pack names a result format need per-test proof. The repository's
    // own test file globs make more files tests (contract §6, "Repository test files").
    let data = test_data_at_run_base(ctx)?;
    let packs = data.with_tests(manifest::builtin()?);
    let packs = packs.as_ref();
    let chosen = crate::config::test_results(ctx.top, crate::config::At::Run(ctx.run_dir), packs)?;
    let needed = crate::test_results::needed(packs, &chosen, frozen.files());
    // A frozen test of a pack with runner forms needs the results of the runner itself.
    let mut runner = crate::test_runner::plan(
        ctx.top,
        &changes::base(ctx.run_dir)?,
        packs,
        &chosen,
        frozen.files(),
        &selected.runs(),
    );
    // The results folder lives until the results are read.
    let folder = if needed.is_empty() && runner.asks.iter().all(Option::is_none) {
        None
    } else {
        Some(crate::test_results::Folder::create()?)
    };
    let checks: Vec<_> = selected
        .runs()
        .into_iter()
        .enumerate()
        .map(|(index, (command, paths))| {
            let id = command_id("test", index);
            CheckCommand {
                label: paths.map_or_else(
                    || "Test command".into(),
                    |paths| format!("Test command (scope `{}`)", paths.join(", ")),
                ),
                command: command.into(),
                source: CheckSource::Test {
                    results: folder.as_ref().map(|folder| folder.file(&id)),
                    ask: runner.asks[index].clone(),
                },
                id,
            }
        })
        .collect();
    let results_by_command: Vec<Option<PathBuf>> = checks
        .iter()
        .map(|check| match &check.source {
            CheckSource::Test { results, .. } => results.clone(),
            _ => None,
        })
        .collect();
    // For each test command: the command, its results file and how ADLC asked it.
    let asked: Vec<Option<(String, PathBuf, crate::test_runner::Ask)>> = checks
        .iter()
        .map(|check| match &check.source {
            CheckSource::Test {
                results: Some(results),
                ask: Some(ask),
            } => Some((check.command.clone(), results.clone(), ask.clone())),
            _ => None,
        })
        .collect();
    let text = std::fs::read_to_string(change_dir(ctx).join("spec.md")).map_err(|e| {
        PackError::new(
            format!("Cannot read spec.md: {e}."),
            "Restore spec.md and its Appendix checks, then call done.",
        )
    })?;
    let spec = spec::parse(&text).map_err(|issues| problems(issues).with_cause("spec-invalid"))?;
    // Build runs the current checks. A check or a file that it runs that changed after the
    // approval shows in the review packet and the gate comment (contract §6).
    let issues = spec.check(&Lookup::from_env(ctx.top));
    if !issues.is_empty() {
        crate::trace::cause("spec-invalid");
    }
    // The done-when checks run first: they are narrow and fast, and a slow test command
    // must not leave them without a result (contract §6, "`build`: the order of the
    // checks"). A failed check stops the test commands from starting.
    let tests = checks;
    let spec_checks = spec.checks();
    let done_when_checks: Vec<(usize, String)> = spec_checks
        .iter()
        .map(|check| (check.number, check.command.clone()))
        .collect();
    let done_lines = spec.done_when();
    let frozen_paths = frozen.existing_paths(ctx.top);
    let defer_inputs = crate::check_defer::Inputs {
        later_review: ctx.later_review,
        frozen: &frozen_paths,
        build_changed: &changed.paths,
        run_dir: ctx.run_dir,
        flaky: &[],
    };
    let mut active_checks = Vec::new();
    let mut deferred_checks = Vec::new();
    for check in spec_checks {
        let done = done_lines
            .iter()
            .find(|line| line.number == check.number)
            .map(|line| line.text.as_str())
            .unwrap_or_default();
        match crate::check_defer::decide(&defer_inputs, &check, done) {
            crate::check_defer::Decision::Defer(reason) => deferred_checks.push(DeferredCheck {
                number: check.number,
                command: check.command.clone(),
                reason: reason.into(),
            }),
            crate::check_defer::Decision::Now(_) => active_checks.push(check),
        }
    }
    let batches = crate::check_batch::plan(ctx.top, &base, packs, &active_checks);
    let mut checks: Vec<CheckCommand> = active_checks
        .into_iter()
        .map(|c| CheckCommand {
            id: format!("check-{}", c.number),
            label: format!("Check {}", c.number),
            command: c.command,
            source: CheckSource::Appendix,
        })
        .collect();
    checks.extend(tests);
    // Still run every command when one program is missing. Keep coverage errors
    // too, so removing a Check cannot turn a broken Appendix into a pass.
    let before = changed.snapshot()?;
    trace_tree_of(ctx, &before);
    // Read the tree once in the check's pre-command read phase, so the ledger does not
    // need a later repository read after the checks.
    let head_tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .ok()
        .map(|subject| subject.git_tree);
    let mut reruns = Reruns::new(ctx, &changed.paths)?;
    if plan.is_some() {
        reruns.before = None;
    }
    // The test commands that count as passed because only their failed tests ran again.
    let mut settled_by_rerun: BTreeSet<String> = BTreeSet::new();
    let failed_first_here =
        crate::failed_tests::last(ctx.run_dir).is_some_and(|record| record["step"] == step);
    if step == "build" || failed_first_here {
        let selected_keys: Vec<String> = selected
            .commands()
            .into_iter()
            .map(crate::command::running::key)
            .collect();
        // A whole command may count as passed from the rerun of its failed tests only when
        // no frozen test needs the proof of a new run of it.
        let may_settle = plan.is_none()
            && frozen.files().is_empty()
            && needed.is_empty()
            && runner.required.is_empty();
        match failed_tests_first(ctx, step, &mut reruns, &selected_keys, may_settle)? {
            Some(FailedFirst::FlakyPass(passes)) => {
                for (command, flaky) in passes {
                    let key = crate::command::running::key(&command);
                    checks.retain(|check| {
                        !(matches!(check.source, CheckSource::Test { .. })
                            && crate::command::running::key(&check.command) == key)
                    });
                    reruns.flaky.push(flaky);
                    settled_by_rerun.insert(command);
                }
            }
            Some(FailedFirst::Refuse(refusal)) => {
                crate::test_failure::save(
                    ctx.top,
                    ctx.run_dir,
                    std::mem::take(&mut reruns.failed),
                )?;
                return Err(refusal);
            }
            Some(FailedFirst::OnBase(error)) => {
                crate::test_failure::save(
                    ctx.top,
                    ctx.run_dir,
                    std::mem::take(&mut reruns.failed),
                )?;
                crate::failed_tests::clear(ctx.run_dir)?;
                let snapshot = changed.snapshot()?;
                return Ok((snapshot, changed, Some(error)));
            }
            None => {}
        }
        if step == "build" || failed_first_here {
            crate::failed_tests::clear(ctx.run_dir)?;
        }
    }
    // Only build overlaps. A static-checks rerun of build runs its own checks next.
    let overlap = if step == "build" {
        overlap_checks(ctx, &changed.paths)
    } else {
        Vec::new()
    };
    let mut passed_runs: Vec<CheckResultRun> = Vec::new();
    let mut reused_test_results: Vec<crate::test_overlap::ReusedResult> = Vec::new();
    let mut pending_test_records: Vec<crate::test_overlap::PendingRecord> = Vec::new();
    let mut selected_counts =
        vec![crate::related_results::Count::Unknown; plan.map_or(0, |plan| plan.commands.len())];
    // Every checked step that runs test commands verifies failed tests on the run base,
    // also the commands of a related-test plan: the base runs the same command, filters
    // included (contract §6, "Tests that fail the same way on the run base").
    let mut verify = Some(VerifyBase {
        verifier: crate::base_failures::Verifier::new(),
        own: None,
        cause: crate::base_failures::BUILD_CAUSE,
    });
    let (result, overlap) = std::thread::scope(|scope| {
        let side = (!overlap.is_empty()).then(|| {
            let base = &base;
            let before = &before;
            scope.spawn(crate::command::slots::carried(move || {
                crate::trace::recording(|| run_overlap(ctx, overlap, base, before))
            }))
        });
        let result = run_checks_with(
            ctx,
            step,
            checks,
            Some(&mut reruns),
            plan.map(|plan| plan.tree.as_str()),
            plan.map(|_| &mut selected_counts),
            verify.as_mut(),
            Some(&mut passed_runs),
            Some(&batches),
            None,
            Some(&mut reused_test_results),
            Some(&before),
            Some(&mut pending_test_records),
        );
        // Wait for the static commands too, so none outlives this check.
        let overlap = side.map_or_else(
            || Overlap {
                passed: Vec::new(),
                reused: Vec::new(),
            },
            |side| match side.join() {
                Ok((overlap, trace)) => {
                    crate::trace::absorb_commands(trace);
                    overlap
                }
                Err(_) => Overlap {
                    passed: Vec::new(),
                    reused: Vec::new(),
                },
            },
        );
        (result, overlap)
    });
    let tests_reused = plan.is_none()
        && !selected.commands().is_empty()
        && selected.commands().iter().all(|command| {
            settled_by_rerun.contains(*command)
                || reused_test_results
                    .iter()
                    .any(|result| result.command == *command)
        });
    let reused_commands: BTreeSet<String> = reused_test_results
        .iter()
        .map(|result| result.command.clone())
        .chain(settled_by_rerun.iter().cloned())
        .collect();
    let result = result.map_err(|mut error| {
        let code = uncovered_code_files(&selected.uncovered);
        if error.cause == Some(TIMED_OUT_CAUSE) && !code.is_empty() {
            error.message.push_str(&format!(
                "\nThe whole test command `{}` ran because no test.scopes entry covers {} {}.",
                selected.command,
                if code.len() == 1 {
                    "the changed file"
                } else {
                    "the changed files"
                },
                backticked(&code)
            ));
        }
        error
    });
    if step == "build" {
        crate::test_failure::save(ctx.top, ctx.run_dir, std::mem::take(&mut reruns.failed))?;
    }
    if let Some(plan) = plan {
        check_selected_tree(ctx, &plan.tree)?;
        remember_related_tests(
            ctx.run_dir,
            step,
            if generated.is_some() {
                "deterministic"
            } else {
                "agent"
            },
            plan,
            &selected_counts,
            gaps,
        );
    }
    watched.unchanged(ctx.top, "the build checks")?;
    // The test commands run after the done-when checks, so a check that edited the code can
    // make a test fail. A failed run reads the tree once more and says so. A passing run reads
    // it below, as every run did before.
    let mut after_checks: Option<AfterChecks<'_>> = None;
    let result = result.map_err(|mut error| {
        if error.kind != crate::ErrorKind::Setup
            && let Ok(after) = read_after_checks(ctx.top, ctx.run_dir, &before, &before_base)
        {
            if !after.paths.is_empty() {
                error.message.push('\n');
                error
                    .message
                    .push_str(&code_changed("A build check command", &after.paths).message);
            }
            after_checks = Some(after);
        }
        error
    });
    if result.is_err()
        && let Some(verify) = verify.as_ref()
    {
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .map(|subject| subject.git_tree)
            .unwrap_or_default();
        crate::base_failures::save_verdict(
            ctx.run_dir,
            &tree,
            verify.verifier.records(),
            &verify.verifier.verdict(),
        )?;
    }
    if issues.is_empty() {
        // A failure only in tests that fail the same way on the run base still needs the
        // proof that the tests of test-first ran and passed. Without it, the failure refuses
        // as any other.
        let on_base =
            matches!(&result, Err(error) if error.cause == Some(crate::base_failures::BUILD_CAUSE));
        let normal_failure = matches!(
            &result,
            Err(error) if error.kind != crate::ErrorKind::Setup && !on_base
        );
        let runs = selected.runs();
        let covered_by_reused = |path: &str| {
            runs.iter().any(|(command, paths)| {
                reused_commands.contains(*command)
                    && paths.as_ref().is_none_or(|paths| {
                        paths
                            .iter()
                            .any(|pattern| adlc_paths::glob::matches(pattern, path))
                    })
            })
        };
        let needed_proof: Vec<(String, String)> = needed
            .iter()
            .filter(|(path, _)| !covered_by_reused(path))
            .cloned()
            .collect();
        let mut asked_proof = asked.clone();
        for (index, (command, _)) in runs.iter().enumerate() {
            if reused_commands.contains(*command)
                && let Some(slot) = asked_proof.get_mut(index)
            {
                *slot = None;
            }
        }
        let results_proof: Vec<PathBuf> = runs
            .iter()
            .enumerate()
            .filter(|(_, (command, _))| !reused_commands.contains(*command))
            .filter(|(index, _)| asked.get(*index).is_none_or(Option::is_none))
            .filter_map(|(index, _)| results_by_command.get(index).cloned().flatten())
            .collect();
        let proven = (|| -> Result<(), PackError> {
            if !on_base && result.is_err() {
                return Ok(());
            }
            if tests_reused {
                return Ok(());
            }
            if let Some(plan) = plan {
                refuse_zero_frozen(plan, &frozen, &selected_counts)?;
                let core = generated.is_some();
                let mut proven = prove_selected_cargo(ctx, plan, &frozen, &selected_counts, core)?;
                proven.extend(prove_selected_results(
                    ctx,
                    plan,
                    &frozen,
                    &needed,
                    &runner,
                    &results_by_command,
                    &asked,
                )?);
                mark_related_verified(ctx, step, plan, &proven, core)?;
                mark_selected_custom_unproven(plan, &frozen, packs, &proven, &mut runner);
            } else {
                crate::test_results::prove(ctx.top, &needed_proof, &results_proof)?;
                prove_runner(ctx.top, frozen.frozen(), &runner.required, &asked_proof)?;
                let runs = test_runs(ctx, &selected, &reruns.flaky, &reused_commands);
                let base = changes::base(ctx.run_dir)?;
                crate::test_proof::cargo_lines(ctx.top, &base, frozen.files(), &runs)?;
            }
            Ok(())
        })();
        let result = match (result, proven) {
            (Err(mut error), Err(proof)) if on_base => {
                error.cause = None;
                error.message.push('\n');
                error.message.push_str(&proof.message);
                error.next = proof.next;
                return Err(error);
            }
            (_, Err(proof)) => return Err(proof),
            (result, Ok(())) => result,
        };
        // The first read after the commands also decides whether the static
        // commands' passes stay: only when the work tree, untracked files
        // included, is the tree that they started on. Tests can write files,
        // such as snapshots. Nothing between the commands and this read
        // writes the work tree, so it is the tree that the commands left.
        let ac = match after_checks {
            Some(ac) => ac,
            None => read_after_checks(ctx.top, ctx.run_dir, &before, &before_base)?,
        };
        crate::test_overlap::record_pending(
            ctx,
            step,
            &pending_test_records,
            &before,
            &ac.now,
            head_tree.as_deref(),
        );
        if normal_failure {
            let mut error = result.expect_err("normal failure is an error");
            let (section, static_unchanged) = if step == "build" {
                match build_failure_static_section(ctx, &before_base, &changed.paths, &ac.current) {
                    Ok(value) => value,
                    Err(failure) => (
                        format!(
                            "Static checks on the same tree: not run ({}).\n",
                            failure.message.trim()
                        ),
                        false,
                    ),
                }
            } else {
                (String::new(), true)
            };
            if !section.is_empty() {
                error.message.push('\n');
                error.message.push_str(&section);
            }
            if step == "build" && !ac.changed && static_unchanged {
                for pass in &overlap.passed {
                    record_static_pass(ctx, &before_base, &before, "build", pass);
                }
            }
            if step == "build" {
                ensure_fix_all(&mut error.next);
            }
            return Err(error);
        }
        let paths = ac.paths;
        if !paths.is_empty() {
            return Err(code_changed(
                "The test command or a done-when check",
                &paths,
            ));
        }
        let on_base = match result {
            Ok(()) => None,
            Err(error) if on_base => Some(error),
            Err(error) => return Err(error),
        };
        // The test commands left the tree as they found it, so their first passes are
        // baselines of this tree. A failed command gives none.
        if on_base.is_none() {
            crate::mutation::build_baseline::save(
                ctx.top,
                ctx.run_dir,
                &changes::base(ctx.run_dir)?,
                &before,
                &reruns.baselines,
            );
        }
        // Later steps on this tree run the same related tests ("One selection per tree").
        if let Some(plan) = plan.or(keep.as_ref()) {
            crate::related_selection::save(
                ctx.run_dir,
                &changes::base(ctx.run_dir)?,
                &before,
                plan,
                if generated.is_some() || keep.is_some() {
                    "deterministic"
                } else {
                    "agent"
                },
            );
        }
        if on_base.is_none() {
            save_check_results(ctx, step, "", &before, &passed_runs, &deferred_checks);
        }
        save_flaky(ctx, step, reruns.flaky)?;
        if !tests_reused {
            save_unproven(ctx, step, std::mem::take(&mut runner.unproven))?;
        }
        if !ac.changed {
            for pass in &overlap.passed {
                record_static_pass(ctx, &before_base, &before, "build", pass);
            }
        }
        if let Some(plan) = plan {
            let scope = selected
                .scope_evidence()
                .ok_or_else(|| selection_error("The selected commands have no scope evidence."))?;
            selected_scope(ctx.run_dir, Some((plan.tree.to_ascii_lowercase(), scope)));
        }
        if let (Some(_), Some(verify)) = (&on_base, verify) {
            if verify.verifier.has_known() {
                verify.verifier.save_known(ctx, step)?;
            } else {
                verify.verifier.save(ctx, step)?;
            }
            crate::trace::cause(verify.cause);
        }
        if step == "build" {
            save_reused_evidence(ctx, step, &overlap.reused)?;
        }
        save_reused_test_evidence(ctx, step, &reused_test_results)?;
        if matches!(step, "build" | "static-checks") && ctx.retroactive.is_none() {
            crate::done_when::record_base(ctx, step, &done_when_checks);
        }
        // Only the fresh post-command read may feed the following static checks.
        Ok((before, ac.after, on_base))
    } else {
        let mut error = problems(issues);
        if let Err(failed) = result {
            error.message.push_str(&format!("\n{}", failed.message));
            error.next.push_str(&format!("\n{}", failed.next));
        }
        Err(error)
    }
}
/// Prove the `required` frozen test files from the results of the runners that ADLC
/// asked (contract §11.1, "Runner results at `build`"). `asked` holds one entry for each
/// test command, in run order.
fn prove_runner(
    top: &Path,
    record: &crate::test_record::Frozen,
    required: &[crate::test_runner::Required],
    asked: &[Option<(String, PathBuf, crate::test_runner::Ask)>],
) -> Result<(), PackError> {
    // The place of each asked command among the asked commands.
    let mut places = Vec::new();
    let mut shown = Vec::new();
    for entry in asked {
        places.push(entry.as_ref().map(|_| shown.len()));
        if let Some((_, _, ask)) = entry {
            shown.push(ask.shown());
        }
    }
    let runs: Vec<crate::test_results::RunnerResults<'_>> = asked
        .iter()
        .flatten()
        .zip(&shown)
        .map(
            |((command, file, ask), args)| crate::test_results::RunnerResults {
                command,
                file,
                format: &ask.format,
                args,
                dir: &ask.dir,
            },
        )
        .collect();
    let frozen: Vec<crate::test_results::FrozenTest> = required
        .iter()
        .map(|file| {
            // Only the frozen bytes count. The change cannot add a marker to them.
            let marker =
                crate::test_runner::frozen_marker(record, top, &file.path, &file.skip_markers);
            crate::test_results::FrozenTest {
                path: file.path.clone(),
                runs: file
                    .runs
                    .iter()
                    .filter_map(|index| places.get(*index).copied().flatten())
                    .collect(),
                skip_marker: marker.is_some(),
                skips_each_test: marker
                    .unwrap_or_else(|| Err("the file holds no skip marker".into())),
            }
        })
        .collect();
    crate::test_results::prove_runner(top, &frozen, &runs)
}

/// The test commands that the build check ran, each with the full logs of its runs, for
/// the result-line proof.
fn test_runs(
    ctx: &Ctx,
    selected: &config::SelectedTest,
    flaky: &[adlc_evidence::FlakyRerun],
    reused: &BTreeSet<String>,
) -> Vec<crate::test_proof::Run> {
    selected
        .runs()
        .into_iter()
        .enumerate()
        .filter(|(_, (command, _))| !reused.contains(*command))
        .map(|(index, (command, paths))| {
            let id = command_id("test", index);
            let first = log_path(ctx, "build", &id);
            let whole = log_path(ctx, "build", &format!("{id}-full"));
            let written = |path: &Path| path.metadata().and_then(|meta| meta.modified()).ok();
            // A flaky pass of a command that stops at its first failed target ran the whole
            // command once more. An older log of such a run is from an earlier check.
            let again = flaky.iter().any(|rerun| rerun.command == command)
                && written(&whole).is_some_and(|whole| Some(whole) >= written(&first));
            let mut logs = vec![first];
            if again {
                logs.push(whole);
            }
            crate::test_proof::Run {
                command: command.to_string(),
                scope: paths.map(|paths| paths.into_iter().map(str::to_string).collect()),
                logs,
            }
        })
        .collect()
}

/// The shipped static commands for `paths` that their pack marks `besideTests`, with their
/// check keys. Build runs them beside its tests (contract §11.1, "Static checks beside
/// build's tests"). Such a command runs no project code and writes nothing. Any other
/// command, such as one that compiles the project or one from config or a package script,
/// waits for `static-checks`. A plan that cannot be read gives none; `static-checks`
/// reports it.
fn overlap_checks(ctx: &Ctx, paths: &[String]) -> Vec<(CheckCommand, String)> {
    let Ok(base) = changes::base(ctx.run_dir) else {
        return Vec::new();
    };
    let Ok(plan) = static_check_plan(ctx.top, ctx.run_dir, &base, paths, false) else {
        return Vec::new();
    };
    let beside: Vec<(CheckCommand, String)> = plan
        .checks
        .into_iter()
        .filter_map(|check| {
            let CheckSource::Static {
                pack,
                shipped: true,
                ..
            } = &check.source
            else {
                return None;
            };
            let name = check.id.strip_prefix(&format!("{}-", pack.id))?;
            let beside = pack
                .static_checks
                .iter()
                .any(|shipped| shipped.id == name && shipped.beside_tests);
            let key = format!("{}/{name}", pack.id);
            beside.then_some((check, key))
        })
        .collect();
    let repository_commands = repository_check_commands(ctx.top, paths, &plan.repository);
    let mut cover_checks: Vec<CoverCheck> = beside
        .iter()
        .filter_map(|(check, _)| command_cover_check(check, &plan.repository))
        .collect();
    cover_checks.extend(
        repository_commands
            .iter()
            .filter_map(|check| command_cover_check(check, &plan.repository)),
    );
    let edges = cover_edges(&cover_checks);
    let skipped = skipped_keys(&cover_checks, &edges);
    beside
        .into_iter()
        .filter(|(_, key)| !skipped.contains(key))
        .collect()
}

/// The passes that the overlapping static commands gave: new passes to record when the
/// tree is unchanged, and passes that a kept cache entry let them skip.
struct Overlap {
    passed: Vec<crate::static_overlap::PassInput>,
    reused: Vec<crate::static_overlap::ReusedPass>,
}

/// Run each overlapping static command once, as `static-checks` would, or skip it when a
/// kept pass matches `snapshot` and `base`. A failure is not kept: `static-checks` runs that
/// command again and reports it.
fn run_overlap(
    ctx: &Ctx,
    checks: Vec<(CheckCommand, String)>,
    base: &str,
    snapshot: &serde_json::Value,
) -> Overlap {
    let mut passed = Vec::new();
    let mut reused = Vec::new();
    for (check, key) in checks {
        let CheckSource::Static { files, .. } = &check.source else {
            continue;
        };
        let cache_files = command_files(&check.command, files);
        if let Some(pass) = crate::static_overlap::lookup(
            ctx.top,
            ctx.run_dir,
            base,
            snapshot,
            &key,
            &check.command,
            &cache_files,
        ) {
            reused.push(crate::static_overlap::ReusedPass::of(&pass));
            continue;
        }
        let Ok(ran) = check.run(ctx, "static-checks") else {
            continue;
        };
        if !ran.passed() {
            continue;
        }
        passed.push(crate::static_overlap::PassInput {
            check: key,
            id: check.id.clone(),
            command: check.command.clone(),
            files: cache_files,
            ms: u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
        });
    }
    Overlap { passed, reused }
}

/// The tree after the build commands, before and after declared check outputs are removed.
struct AfterChecks<'a> {
    after: changes::ChangeSnapshot<'a>,
    /// The raw snapshot after the checks, before declared outputs were removed.
    now: serde_json::Value,
    /// The snapshot after declared outputs were removed, for the following static checks.
    current: serde_json::Value,
    paths: Vec<String>,
    changed: bool,
}

fn read_after_checks<'a>(
    top: &'a Path,
    run_dir: &Path,
    before: &serde_json::Value,
    base: &str,
) -> Result<AfterChecks<'a>, PackError> {
    let mut after = changes::ChangeSnapshot::read_in(top, run_dir, base)?;
    let now = after.snapshot()?;
    let changed = now != *before;
    let moved = changes::differ(before, &now);
    let count = moved.len();
    let paths = without_check_outputs(top, run_dir, before, moved)?;
    let current = if paths.len() != count {
        after = changes::ChangeSnapshot::read_in(top, run_dir, base)?;
        after.snapshot()?
    } else {
        now.clone()
    };
    Ok(AfterChecks {
        after,
        now,
        current,
        paths,
        changed,
    })
}

/// The check key and exact files to pass to the pass cache for a static or repository check.
fn cache_inputs(check: &CheckCommand) -> Option<(String, Vec<String>)> {
    let key = check_command_key(check)?;
    let files = match &check.source {
        CheckSource::Static { files, .. } | CheckSource::Repository { files } => {
            command_files(&check.command, files)
        }
        _ => return None,
    };
    Some((key, files))
}

/// The exact `{files}` list of a command: the files when the command uses `{files}`, and
/// empty for a root command that takes no file words.
fn command_files(command: &str, files: &[String]) -> Vec<String> {
    if uses_files(command) {
        files.to_vec()
    } else {
        Vec::new()
    }
}

/// The refusal section of the static checks that run when `build` fails its tests. Each
/// check runs sequentially on the same tree. Passes that left the tree unchanged are kept
/// for later steps with step `build`. Returns the section and whether the tree stayed
/// unchanged during the static phase.
fn build_failure_static_section(
    ctx: &Ctx,
    base: &str,
    changed_paths: &[String],
    snapshot_before: &serde_json::Value,
) -> Result<(String, bool), PackError> {
    let mut plan = match static_check_plan(ctx.top, ctx.run_dir, base, changed_paths, false) {
        Ok(plan) => plan,
        Err(error) => {
            return Ok((
                format!(
                    "Static checks on the same tree:\nnot run ({})\n",
                    error.message.trim()
                ),
                true,
            ));
        }
    };
    let repository_commands = repository_check_commands(ctx.top, changed_paths, &plan.repository);
    plan.checks.extend(repository_commands);
    let cover_checks: Vec<CoverCheck> = plan
        .checks
        .iter()
        .map(|check| {
            command_cover_check(check, &plan.repository).expect("planned static check has a key")
        })
        .collect();
    let edges = cover_edges(&cover_checks);
    let skipped = skipped_keys(&cover_checks, &edges);
    plan.checks
        .retain(|check| check_command_key(check).is_none_or(|key| !skipped.contains(&key)));
    let mut lines: Vec<String> = Vec::new();
    let mut passed = Vec::new();
    for check in plan.checks {
        let Some((key, files)) = cache_inputs(&check) else {
            continue;
        };
        if let Some(pass) = crate::static_overlap::lookup(
            ctx.top,
            ctx.run_dir,
            base,
            snapshot_before,
            &key,
            &check.command,
            &files,
        ) {
            lines.push(format!(
                "{key}: reused (passed in {} on the same tree)",
                pass.step
            ));
            continue;
        }
        if adlc_base::clock::now() >= ctx.deadline {
            lines.push(format!("{key}: not run (no time left)"));
            continue;
        }
        match check.run(ctx, "static-checks") {
            Ok(ran) if ran.passed() => {
                lines.push(format!("{key}: passed"));
                passed.push(crate::static_overlap::PassInput {
                    check: key,
                    id: check.id.clone(),
                    command: check.command.clone(),
                    files,
                    ms: u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                });
            }
            Ok(ran) => {
                if ran.exit == Exit::TimedOut && adlc_base::clock::now() >= ctx.deadline {
                    lines.push(format!("{key}: not run (no time left)"));
                    continue;
                }
                lines.push(format!("{key}: failed"));
                let tail: Vec<&str> = ran.tail.trim().lines().collect();
                for line in cap_diagnostic_lines(tail) {
                    lines.push(format!("  {line}"));
                }
            }
            Err(error) if error.cause == Some("budget-exhausted") => {
                lines.push(format!("{key}: not run (no time left)"));
            }
            Err(error) => {
                lines.push(format!("{key}: failed"));
                let text = error.message.trim().to_owned();
                for line in cap_diagnostic_lines(text.lines()) {
                    lines.push(format!("  {line}"));
                }
            }
        }
    }
    let after = changes::snapshot(ctx.top, ctx.run_dir)?;
    let changed_paths = changes::differ(snapshot_before, &after);
    let mut section = String::new();
    if !lines.is_empty() {
        section.push_str("Static checks on the same tree:\n");
        for line in &lines {
            section.push_str(line);
            section.push('\n');
        }
    }
    if changed_paths.is_empty() {
        for pass in passed {
            record_static_pass(ctx, base, snapshot_before, "build", &pass);
        }
        Ok((section, true))
    } else {
        section.push_str(&format!(
            "The tree changed while the static checks ran: {}.\n",
            backticked(&changed_paths)
        ));
        Ok((section, false))
    }
}

/// Remove the files that a check created at a pack's declared `checkOutputs` paths, and
/// return the other changed paths. A declared path counts only when it was absent from
/// `before` and from the base, and is now a regular file. Every other path still counts.
pub(crate) fn without_check_outputs(
    top: &Path,
    run_dir: &Path,
    before: &serde_json::Value,
    paths: Vec<String>,
) -> Result<Vec<String>, PackError> {
    let declared: BTreeSet<&str> = manifest::builtin()?
        .iter()
        .flat_map(|pack| pack.check_outputs.iter().map(String::as_str))
        .collect();
    if !paths.iter().any(|path| declared.contains(path.as_str())) {
        return Ok(paths);
    }
    let base = changes::base(run_dir)?;
    let mut kept = Vec::new();
    for path in paths {
        let in_before = before["files"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|file| file["path"] == *path);
        let created = declared.contains(path.as_str())
            && !in_before
            && std::fs::symlink_metadata(top.join(&path)).is_ok_and(|meta| meta.is_file())
            && !changes::existed_at_base(top, &base, &path)?;
        if !created {
            kept.push(path);
            continue;
        }
        record_check_output(top, run_dir, &path)?;
        std::fs::remove_file(top.join(&path)).map_err(|e| {
            PackError::new(
                format!("A check created `{path}`, and ADLC cannot remove it: {e}."),
                format!(
                    "Remove `{path}` or add it to a committed .gitignore, then call done again."
                ),
            )
            .with_cause("code-changed")
        })?;
    }
    Ok(kept)
}

/// The run state file that lists each check output ADLC removed.
pub const CHECK_OUTPUTS_FILE: &str = "check-outputs.jsonl";

/// Append one removed check output, with the SHA-256 of its bytes, before the removal.
fn record_check_output(top: &Path, run_dir: &Path, path: &str) -> Result<(), PackError> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let fail = |e: std::io::Error| {
        PackError::new(
            format!("Cannot record the check output `{path}` before ADLC removes it: {e}."),
            format!("Make the run folder writable, or remove `{path}`, then call done again."),
        )
    };
    let bytes = std::fs::read(top.join(path)).map_err(fail)?;
    let line = serde_json::json!({
        "path": path,
        "sha256": adlc_evidence::lower_hex(&Sha256::digest(bytes)),
    });
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run_dir.join(CHECK_OUTPUTS_FILE))
        .and_then(|mut file| writeln!(file, "{line}"))
        .map_err(fail)
}

/// Run `f`, then remove the declared check outputs that it created in the checkout.
/// Other changes stay for the caller's own checks. Without a readable list of changed
/// paths, nothing is removed, and the clean-tree check still sees every file.
///
/// A created output is a path that only the later list holds. So this reads the lists of
/// changed paths and no file contents: `f` may stop at its deadline, and this work follows.
pub(crate) fn removing_check_outputs<T>(
    ctx: &Ctx,
    f: impl FnOnce() -> Result<T, PackError>,
) -> Result<T, PackError> {
    let changed_paths = || {
        changes::base(ctx.run_dir)
            .and_then(|base| changes::changed_files_in(ctx.top, ctx.run_dir, &base))
    };
    let before = changed_paths().ok();
    let result = f();
    if let Some(before) = before
        && let Ok(after) = changed_paths()
    {
        let listed = before.iter().collect::<BTreeSet<_>>();
        let created = after
            .iter()
            .filter(|path| !listed.contains(path))
            .cloned()
            .collect();
        let before = serde_json::json!({
            "files": before.iter().map(|path| serde_json::json!({"path": path})).collect::<Vec<_>>()
        });
        without_check_outputs(ctx.top, ctx.run_dir, &before, created)?;
    }
    result
}

fn code_changed(what: &str, paths: &[String]) -> PackError {
    PackError::new(
        format!(
            "{what} changed the code while it ran, so the result is not for the code on disk. Changed paths: {}.",
            paths
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "If a check creates a file such as a lock file, keep it and call done again. Otherwise stop the check from editing files, then call done again.",
    ).with_cause("code-changed")
}
pub fn static_checks(ctx: &Ctx) -> Verdict {
    verdict(static_check(ctx, false, None))
}

pub fn static_checks_after_review(ctx: &Ctx) -> Verdict {
    verdict(static_check(ctx, true, None))
}

/// Static checks, using the accepted selection if a moved tree needs build checks.
pub fn static_checks_selected(ctx: &Ctx, plan: &crate::related_plan::Plan) -> Verdict {
    verdict(static_check(ctx, false, Some(plan)))
}

/// Post-review static checks with an in-memory selected plan.
pub fn static_checks_after_review_selected(ctx: &Ctx, plan: &crate::related_plan::Plan) -> Verdict {
    verdict(static_check(ctx, true, Some(plan)))
}
/// Let the workflow refresh a minimal run without invoking build's plan checks.
pub fn built_snapshot_moved(ctx: &Ctx) -> Result<bool, PackError> {
    let Some(tree) = &ctx.built_tree else {
        return Ok(true);
    };
    let head = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?;
    if head.git_tree == *tree {
        return Ok(false);
    }
    // ADLC commits its own run record right after build. That commit moves the tree
    // without changing the product code, so static checks run the pack static checks only.
    Ok(!only_core_metadata_moved(
        ctx.top,
        tree,
        &head.git_tree,
        ctx.folder,
    )?)
}

/// Whether the only difference between `built` and `head` is a single core record commit on
/// top of `built`, whose changed paths are ADLC-generated record files of the run.
fn only_core_metadata_moved(
    top: &Path,
    built: &str,
    head: &str,
    folder: &str,
) -> Result<bool, PackError> {
    let git = |args: &[&str]| -> Result<String, PackError> {
        let out = adlc_evidence::git_read_command(top)
            .map_err(|e| PackError::new(e.message, "Call done again."))?
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| PackError::new(format!("Cannot run git: {e}."), "Call done again."))?;
        if !out.status.success() {
            return Err(PackError::new(
                "Cannot read the git tree after build.",
                "Call done again.",
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().into())
    };
    let Ok(parent_tree) = git(&["rev-parse", "--verify", "HEAD^^{tree}"]) else {
        return Ok(false);
    };
    if parent_tree != built {
        return Ok(false);
    }
    let subject = git(&["log", "-1", "--format=%s"])?;
    if !subject.starts_with("chore(adlc):") {
        return Ok(false);
    }
    let changed = git(&[
        "-c",
        "core.quotePath=false",
        "diff",
        "--name-only",
        built,
        head,
    ])?;
    let allowed = [
        format!(".adlc/changes/{folder}/run-record.json"),
        format!(".adlc/changes/{folder}/premortem-cover.json"),
    ];
    let moved: Vec<&str> = changed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    Ok(!moved.is_empty() && moved.iter().all(|path| allowed.iter().any(|ok| ok == path)))
}
pub fn mutation(ctx: &Ctx) -> Verdict {
    crate::mutation::check(ctx)
}
pub fn may_write_mutation() -> &'static [&'static str] {
    static GLOBS: OnceLock<Vec<&'static str>> = OnceLock::new();
    GLOBS.get_or_init(|| {
        let mut globs = may_write_test_first().to_vec();
        globs.push(".adlc/changes/{folder}/mutation.json");
        globs
    })
}
/// The mutation globs of the packs that own a file this run changed.
///
/// Without such a pack, or when the changed files cannot be read, this is
/// [`may_write_mutation`].
pub fn may_write_mutation_in_use(top: &Path, run_dir: &Path) -> Vec<String> {
    let all = || may_write_mutation().iter().map(|g| g.to_string()).collect();
    let Ok(packs) = manifest::builtin() else {
        return all();
    };
    let Ok(files) =
        changes::base(run_dir).and_then(|base| changes::changed_files_in(top, run_dir, &base))
    else {
        return all();
    };
    let mut globs = sorted_test_files(
        packs
            .iter()
            .filter(|pack| files.iter().any(|file| pack.owns(file))),
    );
    if globs.is_empty() {
        return all();
    }
    globs.push(".adlc/changes/{folder}/mutation.json".into());
    globs
}
fn sorted_test_files<'a>(packs: impl IntoIterator<Item = &'a manifest::Pack>) -> Vec<String> {
    packs
        .into_iter()
        .flat_map(|pack| pack.test_files.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
/// The built-in packs that own a tracked or untracked file in the repository, in
/// built-in order.
///
/// Without such a pack, or when the files cannot be listed, this is every built-in
/// pack, as in [`may_write_mutation_in_use`].
pub fn packs_in_use(top: &Path) -> Vec<&'static manifest::Pack> {
    let Ok(packs) = manifest::builtin() else {
        return Vec::new();
    };
    let all = || packs.iter().collect();
    let Ok(paths) = changes::visible_paths(top) else {
        return all();
    };
    let mut used = vec![false; packs.len()];
    for path in paths.split(|byte| *byte == 0) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        for (pack, used) in packs.iter().zip(used.iter_mut()) {
            *used = *used || pack.owns(path);
        }
        if used.iter().all(|used| *used) {
            break;
        }
    }
    let in_use: Vec<_> = packs
        .iter()
        .zip(used)
        .filter_map(|(pack, used)| used.then_some(pack))
        .collect();
    if in_use.is_empty() { all() } else { in_use }
}
/// The test-first globs of [`packs_in_use`]. The guard still allows
/// [`may_write_test_first`] and [`test_module_files`].
pub fn may_write_test_first_in_use(top: &Path) -> Vec<String> {
    sorted_test_files(packs_in_use(top))
}
/// The `test.dataFiles` and `test.files` globs of the run base's config, which `test-first`
/// and `mutation` may also write (contract §6, "Test data files" and "Repository test files").
/// Without a readable base config, or with one that the checks refuse, the list is empty.
pub fn test_data_globs(top: &Path, run_dir: &Path) -> Vec<String> {
    let data = crate::test_data::TestData::of_run(top, run_dir);
    data.globs()
        .iter()
        .chain(data.test_globs())
        .cloned()
        .collect()
}
/// The files that `test-first` may write besides `testFiles`: each file that a `testModules`
/// rule covers and that holds a test module on disk now (contract 11.1). A file without a module
/// stays closed to `test-first`. When the files cannot be listed, the list is empty.
pub fn test_module_files(top: &Path) -> Vec<String> {
    let globs = crate::test_modules::globs();
    if globs.is_empty() {
        return Vec::new();
    }
    // A fixed-string prefilter only narrows the files to parse; the grammar decides.
    // Trusted git reads pathspecs literally, so the globs filter the listed paths here.
    let Ok(out) = changes::git(top, &["grep", "-l", "-z", "--untracked", "-F", "cfg"]) else {
        return Vec::new();
    };
    out.stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .filter(|path| !path.is_empty() && crate::test_modules::rule_for(path).is_some())
        .filter(|path| {
            std::fs::read(top.join(path)).is_ok_and(|bytes| {
                matches!(
                    crate::test_modules::find(path, &bytes),
                    Some(crate::test_modules::Modules::Parsed { spans, .. }) if !spans.is_empty()
                )
            })
        })
        .map(str::to_owned)
        .collect()
}
/// Whether a format check runs: a repository check with `"kind": "format"` in the working
/// tree's `.adlc/config.json`, or a format check of a pack in [`packs_in_use`] that has no
/// `configuredBy`, has a marker at the repository root at `HEAD`, or that the config replaces.
pub fn formatter_in_use(top: &Path) -> bool {
    if config::repository_checks(top, config::At::Worktree)
        .is_ok_and(|checks| checks.iter().any(config::RepositoryCheck::is_format))
    {
        return true;
    }
    let overrides = manifest::builtin()
        .ok()
        .and_then(|packs| config::static_checks(top, config::At::Worktree, packs).ok())
        .unwrap_or_default();
    packs_in_use(top).iter().any(|pack| {
        pack.static_checks.iter().any(|check| {
            check.format
                && (overrides.contains_key(&format!("{}/{}", pack.id, check.id))
                    || crate::static_commands::configured(top, "HEAD", check))
        })
    })
}
struct StaticCheckPlan {
    checks: Vec<CheckCommand>,
    replaced: Vec<serde_json::Value>,
    /// The repository checks from the run's config, validated against the packs.
    repository: Vec<config::RepositoryCheck>,
    /// Team lint blocks that stay prose, one line each.
    team_notices: Vec<String>,
    lint: Vec<adlc_lint::Doc>,
    lint_checks: Vec<String>,
}

fn owned_files<'a>(
    top: &'a Path,
    pack: &'a manifest::Pack,
    files: &'a [String],
) -> impl Iterator<Item = &'a String> {
    files
        .iter()
        .filter(move |file| pack.owns(file) && top.join(file).is_file())
}

pub fn static_check_instruction(top: &Path, run_dir: &Path) -> Result<Option<String>, PackError> {
    let base = changes::base(run_dir)?;
    let files = changes::changed_files_in(top, run_dir, &base)?;
    let packs = manifest::builtin()?;
    let overrides = config::static_checks(top, config::At::Run(run_dir), packs)?;
    let resolver = Resolver::new(top, &base, &overrides);
    let mut entries = Vec::new();
    for pack in packs {
        if owned_files(top, pack, &files).next().is_none() {
            continue;
        }
        for check in &pack.static_checks {
            let key = format!("{}/{}", pack.id, check.id);
            let resolved = resolver.resolve(&key, check);
            let (action, reason) = match resolved.source {
                Source::Config => ("runs", ".adlc/config.json staticChecks".into()),
                Source::Script(name) => ("runs", format!("package.json script {name}").into()),
                Source::Pack => match resolved.fallback {
                    Some(fallback) => ("falls back to", fallback.reason()),
                    None => continue,
                },
                Source::Unconfigured => {
                    entries.push(format!(
                        "{key} does not run (the run base {}; set staticChecks {key} in .adlc/config.json to run it)",
                        crate::static_commands::not_configured_reason_at(top, &base, check)
                    ));
                    continue;
                }
            };
            let command = resolved.command.replace(['\r', '\n'], " ");
            entries.push(format!("{key} {action} `{command}` ({reason})"));
        }
    }
    Ok((!entries.is_empty()).then(|| format!("Static checks: {}.", entries.join("; "))))
}

/// The nearest-package form of a pack check for `files`, or `None` to run the check at
/// the repository root. All files must share one package folder below the root.
pub(crate) fn nearest_command(
    top: &Path,
    check: &manifest::StaticCheck,
    files: &[String],
) -> Option<String> {
    let nearest = check.nearest.as_ref()?;
    let mut folders = files.iter().map(|file| {
        crate::mutation::related::nearest_package(top, file, &nearest.package)
            .map(|(folder, _)| folder)
    });
    let folder = folders.next()??;
    if folders.any(|other| other.as_deref() != Some(folder.as_str())) || folder.is_empty() {
        return None;
    }
    let manifest = format!("{folder}/{}", nearest.package.manifest);
    manifest::plain_output(&manifest).then(|| nearest.command.replacen("{manifest}", &manifest, 1))
}

/// `nearest` runs pack checks for the nearest package of the files when the pack allows it.
fn static_check_plan(
    top: &Path,
    run_dir: &Path,
    base: &str,
    files: &[String],
    nearest: bool,
) -> Result<StaticCheckPlan, PackError> {
    let mut checks = Vec::new();
    let mut replaced = Vec::new();
    let mut lint = Vec::new();
    let mut lint_checks = Vec::new();
    let packs = manifest::builtin()?;
    let overrides = config::static_checks(top, config::At::Run(run_dir), packs)?;
    let repository = config::repository_checks(top, config::At::Run(run_dir))?;
    config::validate_repository_covers(&repository, packs)?;
    let resolver = Resolver::new(top, base, &overrides);
    let choice = crate::rule_packs::at_base(top, base)?;
    for pack in packs {
        let owned: Vec<_> = owned_files(top, pack, files).cloned().collect();
        if !owned.is_empty() {
            for check in &pack.static_checks {
                let key = format!("{}/{}", pack.id, check.id);
                let resolved = resolver.resolve(&key, check);
                if resolved.source == Source::Unconfigured {
                    continue;
                }
                let shipped = resolved.source == Source::Pack;
                if !shipped {
                    replaced.push(serde_json::json!({"check":key,"command":resolved.command}));
                } else if let Some(file) = &check.lint {
                    // A lint pack that the run base's choice leaves out does not run.
                    if let Some(doc) = crate::lint::document(pack, file, &choice)? {
                        lint.push(doc);
                        lint_checks.push(key);
                    }
                    continue;
                }
                let scoped = (shipped && nearest)
                    .then(|| nearest_command(top, check, &owned))
                    .flatten();
                checks.push(CheckCommand {
                    id: format!("{}-{}", pack.id, check.id),
                    label: format!("Static check `{key}`"),
                    command: scoped.unwrap_or_else(|| resolved.command.into_owned()),
                    source: CheckSource::Static {
                        pack,
                        shipped,
                        files: owned.clone(),
                    },
                });
            }
        }
    }
    // Team rules from the run base only add findings, on top of the pack rules.
    let team = if files.is_empty() {
        crate::team_lint::TeamLint::default()
    } else {
        crate::team_lint::for_paths(top, base, files)?
    };
    if !team.docs.is_empty() {
        lint_checks.push(crate::team_lint::PACK.into());
    }
    lint.extend(team.docs);
    Ok(StaticCheckPlan {
        checks,
        replaced,
        repository,
        lint,
        lint_checks,
        team_notices: team.notices,
    })
}

/// Check only files changed since build without replacing static-checks evidence.
/// `watched` is mutation's snapshot of the tests, which the checks may not change.
pub(crate) fn mutation_static_checks(
    ctx: &Ctx,
    watched: &test_record::Frozen,
    base: &str,
    changed: &mut changes::ChangeSnapshot<'_>,
    paths: &[String],
) -> Result<(), PackError> {
    crate::static_overlap::clear_reused(ctx.run_dir)?;
    if paths.is_empty() {
        return Ok(());
    }
    let snapshot = changes::snapshot(ctx.top, ctx.run_dir)?;
    let plan = static_check_plan(ctx.top, ctx.run_dir, base, paths, true)?;
    let report = crate::lint::run_files(ctx.top, changed, plan.lint, paths, Some(ctx.deadline))?;
    let cover_checks: Vec<CoverCheck> = plan
        .checks
        .iter()
        .filter_map(|check| command_cover_check(check, &[]))
        .collect();
    let edges = cover_edges(&cover_checks);
    let skipped = skipped_keys(&cover_checks, &edges);
    let mut checks: Vec<CheckCommand> = plan
        .checks
        .into_iter()
        .filter(|check| check_command_key(check).is_none_or(|key| !skipped.contains(&key)))
        .collect();
    let mut reused = Vec::new();
    checks.retain(|check| {
        let Some((key, files)) = cache_inputs(check) else {
            return true;
        };
        if let Some(pass) = crate::static_overlap::lookup(
            ctx.top,
            ctx.run_dir,
            base,
            &snapshot,
            &key,
            &check.command,
            &files,
        ) {
            reused.push(crate::static_overlap::ReusedPass::of(&pass));
            false
        } else {
            true
        }
    });
    let (mut result, ran_passes) = run_checks_recording(ctx, "mutation-static-checks", checks);
    if let Some(message) = crate::lint::failure(&report) {
        crate::trace::cause("lint-failed");
        let message = if plan.lint_checks.is_empty() {
            message
        } else {
            format!("{message}\nStatic checks: {}", plan.lint_checks.join(", "))
        };
        match &mut result {
            Err(error) => {
                error.message.push_str(&format!("\n{message}"));
                if error.kind == crate::ErrorKind::Setup {
                    error.kind = crate::ErrorKind::Other;
                    error.cause = None;
                    error
                        .next
                        .push_str("\nFix the lint findings as well, then call done.");
                }
            }
            Ok(()) => {
                result = Err(PackError::new(
                    message,
                    "Dispatch the mutation builder to fix the new tests, then call done.",
                ));
            }
        }
    }
    let watched_result = watched.unchanged(ctx.top, "the static checks");
    let after = changes::snapshot(ctx.top, ctx.run_dir)?;
    if watched_result.is_ok() && result.is_ok() && after == snapshot {
        for pass in &ran_passes {
            record_static_pass(ctx, base, &snapshot, "mutation", pass);
        }
        save_reused_evidence(ctx, "mutation", &reused)?;
    }
    watched_result?;
    result
}

fn static_check(
    ctx: &Ctx,
    after_review: bool,
    selected: Option<&crate::related_plan::Plan>,
) -> Result<(), PackError> {
    clear_related_tests(ctx.run_dir);
    if let Some(plan) = selected {
        selected_scope(ctx.run_dir, None);
        let frozen = Record::at(ctx)?;
        selected_from_plan(ctx, plan, &frozen, false)?;
    } else {
        clear_selected_scope(ctx.run_dir);
    }
    match std::fs::remove_file(ctx.run_dir.join("lint.json")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot remove the old lint.json: {e}."),
                "Make the run folder writable, then call done to rerun static checks.",
            ));
        }
    }
    clear_flaky(ctx.run_dir)?;
    clear_unproven(ctx.run_dir)?;
    crate::static_overlap::clear_reused(ctx.run_dir)?;
    crate::test_overlap::clear_reused(ctx.run_dir)?;
    crate::mutation::syntax_covered::clear(ctx.run_dir);
    crate::base_failures::clear(ctx.run_dir)?;
    crate::base_failures::clear_known_statement(ctx.run_dir)?;
    crate::base_failures::clear_verdict(ctx.run_dir)?;
    let record_path = ctx.run_dir.join("static-checks.json");
    match std::fs::remove_file(&record_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(PackError::new(
                format!("Cannot remove the old static-checks.json: {e}."),
                "Make the run folder writable, then call done to rerun static checks.",
            ));
        }
    }
    // Keep validating the cache format, but never let its contents skip checks.
    changes::load_built(ctx.run_dir)?;
    let base = changes::base(ctx.run_dir)?;
    let mut build_error: Option<PackError> = None;
    let mut build_on_base: Option<PackError> = None;
    // After review, a changed tree must get an explicit build statement.
    let (built, mut changed) = if !after_review && built_snapshot_moved(ctx)? {
        match build_checked(ctx, "static-checks", false, selected) {
            Ok((built, changed, on_base)) => {
                changes::save_built(ctx.run_dir, &built)?;
                build_on_base = on_base;
                (built, changed)
            }
            Err(error) => {
                build_error = Some(error);
                let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base)?;
                let built = changed.snapshot()?;
                (built, changed)
            }
        }
    } else {
        let changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base)?;
        (changed.snapshot()?, changed)
    };
    trace_tree_of(ctx, &built);
    // A command that edits the tests it runs cannot prove them.
    let watched = test_record::freeze(
        ctx.top,
        &Record::at_with(ctx, Some(&changed.paths))?.existing_paths(ctx.top),
    )?;
    let mut plan = static_check_plan(ctx.top, ctx.run_dir, &base, &changed.paths, false)?;
    // The repository's own checks run here, from the run's config (§11.1). Format and lint
    // checks also run at test-first.
    let repository_commands = repository_check_commands(ctx.top, &changed.paths, &plan.repository);
    plan.checks.extend(repository_commands);
    let cover_checks: Vec<CoverCheck> = plan
        .checks
        .iter()
        .map(|check| {
            command_cover_check(check, &plan.repository).expect("planned static check has a key")
        })
        .collect();
    let edges = cover_edges(&cover_checks);
    let skipped = skipped_keys(&cover_checks, &edges);
    // The packs whose command that covers their syntaxCheck runs here in its root form, or
    // is reused from build on the same files. A running check that covers that command can
    // cover the pack's syntaxCheck too.
    let mut syntax_covering: Vec<(&'static manifest::Pack, String)> = Vec::new();
    for pack in manifest::builtin()? {
        let Some(check) = pack
            .static_checks
            .iter()
            .find(|check| check.covers_syntax_check)
        else {
            continue;
        };
        let key = format!("{}/{}", pack.id, check.id);
        let Some(index) = plan
            .checks
            .iter()
            .position(|command| check_command_key(command).as_deref() == Some(key.as_str()))
        else {
            continue;
        };
        if skipped.contains(&key) {
            if let Some(&root) = covering_roots(&edges, index).first() {
                syntax_covering.push((pack, plan.checks[root].command.clone()));
            }
        } else if matches!(
            &plan.checks[index].source,
            CheckSource::Static { shipped: true, .. }
        ) {
            syntax_covering.push((pack, check.command.clone()));
        }
    }
    plan.checks
        .retain(|check| check_command_key(check).is_none_or(|key| !skipped.contains(&key)));
    plan.replaced.retain(|entry| {
        entry["check"]
            .as_str()
            .is_none_or(|key| !skipped.contains(key))
    });
    // A command that passed on this tree in an earlier step runs no second time.
    let mut reused = Vec::new();
    plan.checks.retain(|check| {
        let Some((key, files)) = cache_inputs(check) else {
            return true;
        };
        let Some(pass) = crate::static_overlap::lookup(
            ctx.top,
            ctx.run_dir,
            &base,
            &built,
            &key,
            &check.command,
            &files,
        ) else {
            return true;
        };
        reused.push(crate::static_overlap::ReusedPass::of(&pass));
        false
    });
    let report = crate::lint::run(ctx.top, &mut changed, plan.lint)?;
    let (mut result, ran_passes) = run_checks_recording(ctx, "static-checks", plan.checks);
    let mut lint_record = report.to_json();
    if !plan.team_notices.is_empty() {
        lint_record["teamNotices"] = serde_json::json!(plan.team_notices);
    }
    std::fs::write(ctx.run_dir.join("lint.json"), lint_record.to_string()).map_err(|e| {
        PackError::new(
            format!("Cannot write lint.json: {e}."),
            "Make the run folder writable, then call done to rerun static checks.",
        )
    })?;
    if let Some(message) = crate::lint::failure(&report) {
        crate::trace::cause("lint-failed");
        let message = if plan.lint_checks.is_empty() {
            message
        } else {
            format!("{message}\nStatic checks: {}", plan.lint_checks.join(", "))
        };
        match &mut result {
            Err(error) => {
                not_only_on_base(error);
                error.message.push_str(&format!("\n{message}"));
                if error.kind == crate::ErrorKind::Setup {
                    error.kind = crate::ErrorKind::Other;
                    error.cause = None;
                    error
                        .next
                        .push_str("\nFix the lint findings as well, then call done.");
                }
            }
            Ok(()) => {
                result = Err(PackError::new(
                    message,
                    "Dispatch the builder to fix every failed check, then call done. ADLC runs every check itself.",
                ))
            }
        }
    }
    let watched_result = watched.unchanged(ctx.top, "the static checks");
    let after_tree = changes::snapshot(ctx.top, ctx.run_dir)?;
    let moved = changes::differ(&built, &after_tree);
    let moved_count = moved.len();
    let paths = without_check_outputs(ctx.top, ctx.run_dir, &built, moved)?;
    let after_clean = if paths.len() != moved_count {
        changes::snapshot(ctx.top, ctx.run_dir)?
    } else {
        after_tree
    };
    if watched_result.is_ok() && paths.is_empty() && after_clean == built {
        for pass in &ran_passes {
            record_static_pass(ctx, &base, &built, "static-checks", pass);
        }
    }
    let mut errors: Vec<PackError> = Vec::new();
    if let Err(error) = watched_result {
        errors.push(error);
    }
    if !paths.is_empty() {
        errors.push(code_changed("A static check", &paths));
    }
    if let Some(error) = build_error {
        errors.push(error);
    }
    if let Err(error) = result {
        errors.push(error);
    }
    if !errors.is_empty() {
        return Err(combine_errors(errors));
    }
    // Every check passed and the tree is as it was, so mutation may skip the baseline syntax
    // check of each covered pack on this tree.
    crate::mutation::syntax_covered::save(ctx.top, ctx.run_dir, &base, &built, &syntax_covering);
    save_reused_evidence(ctx, "static-checks", &reused)?;
    let bytes = serde_json::to_vec(&plan.replaced).map_err(|e| {
        PackError::new(
            format!("Cannot encode static-checks.json: {e}."),
            "Call done to rerun static checks.",
        )
    })?;
    std::fs::write(record_path, bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write static-checks.json: {e}."),
            "Make the run folder writable, then call done to rerun static checks.",
        )
    })?;
    if let Some(error) = build_on_base {
        crate::failed_tests::clear(ctx.run_dir)?;
        return Err(error);
    }
    Ok(())
}

/// Runtime manifests become static step globs once, not once per request.
pub fn may_write_test_first() -> &'static [&'static str] {
    static GLOBS: OnceLock<Vec<&'static str>> = OnceLock::new();
    GLOBS.get_or_init(|| {
        let union: BTreeSet<_> = manifest::builtin()
            .expect("built-in packs are validated by tests")
            .iter()
            .flat_map(|p| p.test_files.iter().cloned())
            .collect();
        union
            .into_iter()
            .map(|s| &*Box::leak(s.into_boxed_str()))
            .collect()
    })
}

#[cfg(test)]
#[path = "../tests/support/format_step.rs"]
mod format_tests;

#[cfg(test)]
#[path = "../tests/support/nearest_step.rs"]
mod nearest_tests;

/// What one static check did when doctor ran it outside a run.
#[derive(Debug, PartialEq, Eq)]
pub enum DryRun {
    Passed,
    /// It failed and named a file and location: the command works and found errors.
    Located(Exit),
    /// It failed and named no file and location: test-first refuses this.
    Unlocated(Exit, String),
    /// It failed: a format or lint check, which test-first reads by file name.
    Failed(Exit),
    /// It cannot run: the error says why.
    NotRun(String),
}

/// How many files doctor's dry run passes to a command that uses `{files}`.
const DRY_RUN_FILES: usize = 3;

/// The first tracked files of `pack` that exist, sorted, for a dry run of a `{files}` command.
fn dry_run_files(top: &Path, pack: &manifest::Pack) -> Vec<String> {
    let Ok(output) = std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(top)
        .output()
    else {
        return Vec::new();
    };
    let mut files: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|file| !file.is_empty() && pack.owns(file) && top.join(file).is_file())
        .map(String::from)
        .collect();
    files.sort();
    files.truncate(DRY_RUN_FILES);
    files
}

/// Run one static check command once in `top`, as doctor's dry run, and say how test-first
/// would read its output. A command with `{files}` gets the first tracked files of the pack,
/// so the dry run shows whether the command starts. Any other command gets no file arguments.
pub fn dry_run_static_check(
    top: &Path,
    pack: &manifest::Pack,
    check: &manifest::StaticCheck,
    command: &str,
) -> DryRun {
    let uses_files = uses_files(command);
    let files = if uses_files {
        let files = dry_run_files(top, pack);
        if files.is_empty() {
            return DryRun::NotRun(format!(
                "it uses {{files}}, and git tracks no file of the `{}` pack to pass",
                pack.id
            ));
        }
        files
    } else {
        Vec::new()
    };
    let limits = Limits {
        id: "doctor-static-check".into(),
        kind: Kind::Static,
        tail_bytes: command::LOG_BYTES,
        ..Limits::default()
    };
    // The pack's own command runs a tool that `setup.bins` finds, as the checks run it.
    let runs = if command == check.command {
        crate::setup::resolved(top, pack, command)
    } else {
        command.to_owned()
    };
    let ran = match if uses_files {
        command::run_args(top, &runs, &files, &limits)
    } else {
        command::run(top, &runs, &limits)
    } {
        Ok(ran) => ran,
        Err(error) => return DryRun::NotRun(error.message),
    };
    if ran.passed() {
        DryRun::Passed
    } else if check.format || check.lint.is_some() {
        DryRun::Failed(ran.exit)
    } else if has_located_diagnostic(&ran.tail) {
        DryRun::Located(ran.exit)
    } else {
        let tail = cap_diagnostic_lines(ran.tail.lines()).join("\n");
        DryRun::Unlocated(ran.exit, tail)
    }
}

#[cfg(test)]
mod unproven_tests {
    use super::*;

    fn record(step: &str, tree: &str, file: &str) -> Vec<u8> {
        serde_json::to_vec(&adlc_evidence::UnprovenTests {
            schema: adlc_evidence::UNPROVEN_SCHEMA.into(),
            step: step.into(),
            tree: tree.into(),
            files: vec![file.into()],
            commands: vec!["npm test".into()],
        })
        .unwrap()
    }

    #[test]
    fn a_removed_or_rewritten_run_file_does_not_hide_the_checked_record() {
        let dir = adlc_conformance::fixture::Scratch::temp("unproven-in-memory");
        let run_dir: &Path = &dir;
        let tree = "a".repeat(40);
        let bytes = record("build", &tree, "tests/a.test.js");
        // The check of this process kept the record, and a leftover process removed the file.
        remember_unproven(run_dir, "build", Some(bytes.clone()));
        assert!(!run_dir.join(UNPROVEN_FILE).exists());
        assert_eq!(
            statement_unproven(run_dir, "build", &tree).unwrap(),
            Some(bytes.clone())
        );
        // A rewritten file does not count either.
        std::fs::write(
            run_dir.join(UNPROVEN_FILE),
            record("build", &tree, "tests/other.test.js"),
        )
        .unwrap();
        assert_eq!(
            statement_unproven(run_dir, "build", &tree).unwrap(),
            Some(bytes)
        );
        // A check that proved every test keeps no record, whatever file appears.
        remember_unproven(run_dir, "build", None);
        assert_eq!(statement_unproven(run_dir, "build", &tree).unwrap(), None);
        // Another step's check ran last, so this statement ran no tests.
        remember_unproven(run_dir, "static-checks", None);
        assert_eq!(statement_unproven(run_dir, "build", &tree).unwrap(), None);
        // Without a check in this process, the run file counts.
        clear_unproven(run_dir).unwrap();
        let bytes = record("build", &tree, "tests/a.test.js");
        std::fs::write(run_dir.join(UNPROVEN_FILE), &bytes).unwrap();
        assert_eq!(
            statement_unproven(run_dir, "build", &tree).unwrap(),
            Some(bytes)
        );
    }
}

#[cfg(test)]
mod failed_first_tests {
    use super::*;

    /// Each row: the step and the failed commands of the last failed-test record, or no
    /// record, and the run order of the planned commands `a`, `b`, `c` and `d`.
    #[test]
    fn a_review_retry_runs_the_commands_that_failed_first_and_every_command() {
        let planned: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        type Record<'a> = Option<(&'a str, &'a [&'a str])>;
        let rows: &[(Record, &[usize])] = &[
            (None, &[0, 1, 2, 3]),
            (Some(("review", &["c"])), &[2, 0, 1, 3]),
            (Some(("review", &["d", "b"])), &[1, 3, 0, 2]),
            (Some(("review", &["other"])), &[0, 1, 2, 3]),
            (Some(("build", &["c"])), &[0, 1, 2, 3]),
        ];
        for (record, order) in rows {
            let dir = adlc_conformance::fixture::Scratch::temp("failed-first");
            if let Some((step, failed)) = record {
                let failed: Vec<_> = failed
                    .iter()
                    .map(|command| {
                        crate::failed_tests::Failed::of(
                            command,
                            "exit code 101",
                            "test x ... FAILED\n",
                        )
                    })
                    .collect();
                crate::failed_tests::save(&dir, step, None, &failed);
            }
            let got = failed_first(&dir, "review", &planned);
            assert_eq!(got, *order, "{record:?}");
        }
    }
}
