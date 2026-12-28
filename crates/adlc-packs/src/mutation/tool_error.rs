//! A built-in mutator that fails to initialize the same way twice is a tool error of
//! ADLC, not a failure of the change. No mutant ran, so the result is never a pass.
//!
//! Only the load of a built-in pack's mutator counts: the read of its embedded assets and
//! the engine's load of them. Nothing in the checkout feeds either. Every other failure
//! keeps its refusal.
use super::{
    engine_error, error, explained_text, explained_within_cap, explanations, is_test,
    lines_to_mutate, non_production_rules, ordinary_not_run, owned_input, related, resumes,
    saved_result, unexplained,
};
use crate::{PackError, changes, manifest::Pack, steps::Ctx, test_record::Frozen};
use adlc_evidence::{
    MUTATION_TOOL_ERROR_REASON, MUTATION_TOOL_ERROR_SCHEMA, MutationToolError,
    MutationToolErrorKind, MutationToolErrorStage,
};
use serde_json::Value;
use std::{
    cell::Cell,
    fs,
    io::{ErrorKind, Read},
    path::Path,
    time::Instant,
};

/// What a mutation check gives when it does not refuse.
#[derive(Debug, Clone, PartialEq)]
pub enum MutationOutcome {
    /// The totals of a check that finished. They hold `notRun` when mutation did not run.
    Passed(Value),
    /// The built-in mutator failed to initialize the same way twice. No mutant ran.
    ToolError(MutationToolError),
}

/// A check that did not refuse. A tool error keeps the refusal of its failure, for the
/// callers that read only totals or a verdict.
#[derive(Debug)]
pub(crate) enum Checked {
    Passed(Value),
    ToolError {
        evidence: MutationToolError,
        error: PackError,
    },
}

impl Checked {
    /// The totals of a finished check. A tool error is its refusal, never a pass.
    pub(crate) fn totals(self) -> Result<Value, PackError> {
        match self {
            Self::Passed(totals) => Ok(totals),
            Self::ToolError { error, .. } => Err(error),
        }
    }

    pub(crate) fn outcome(self) -> MutationOutcome {
        match self {
            Self::Passed(totals) => MutationOutcome::Passed(totals),
            Self::ToolError { evidence, .. } => MutationOutcome::ToolError(evidence),
        }
    }
}

/// Where the load of a pack's mutator failed, and its refusal.
#[derive(Debug, PartialEq)]
pub(super) struct LoadFailure {
    pub(super) stage: MutationToolErrorStage,
    pub(super) error: PackError,
}

impl LoadFailure {
    /// The read of a pack asset failed.
    pub(super) fn asset(error: PackError) -> Self {
        Self {
            stage: MutationToolErrorStage::PackAsset,
            error,
        }
    }

    /// The engine refused the assets.
    pub(super) fn engine(error: PackError) -> Self {
        Self {
            stage: MutationToolErrorStage::MutatorLoad,
            error,
        }
    }
}

/// A mutator that did not initialize.
pub(super) enum InitFailure {
    /// A failure that keeps its refusal.
    Plain(PackError),
    /// The same failure of a built-in pack, twice in one call.
    Repeated(LoadFailure),
}

/// One initialization of a pack's mutator. A built-in pack gets a second attempt when the
/// first fails and the call has time left. Any other pack gets one attempt, as before.
/// The failure is repeated only when the second attempt also ends in the time of the call.
pub(super) fn twice<T>(
    builtin: bool,
    deadline: Instant,
    mut attempt: impl FnMut() -> Result<T, LoadFailure>,
) -> Result<T, InitFailure> {
    let first = match attempt() {
        Ok(value) => return Ok(value),
        Err(failure) => failure,
    };
    if !builtin || adlc_base::clock::now() >= deadline {
        return Err(InitFailure::Plain(first.error));
    }
    match attempt() {
        Ok(value) => Ok(value),
        Err(second) if second == first && adlc_base::clock::now() < deadline => {
            Err(InitFailure::Repeated(second))
        }
        Err(second) => Err(InitFailure::Plain(second.error)),
    }
}

/// What the check held when the initialization started.
pub(super) struct Held<'a> {
    /// The mutation folder of the run.
    pub(super) state: &'a Path,
    /// The tests that no command may change.
    pub(super) watched: &'a Frozen,
    /// The snapshot of the checkout.
    pub(super) before: &'a Value,
    pub(super) base: &'a str,
    /// The changed files that `test.ciOnlyPaths` left to CI.
    pub(super) ci_only: &'a [String],
    /// Set when the call must leave explained.json as it is.
    pub(super) keeps_list: &'a Cell<bool>,
}

/// The result of a failed initialization of the mutator of `pack`.
///
/// A repeated failure is a tool error only when all of these hold. Otherwise the call
/// refuses, with the failure's own refusal or with the refusal of the check that failed.
/// - No restore journal is left, so no mutant can be in the source.
/// - The watched tests and the whole checkout are as they were.
/// - The pack has a mutator, and that mutator reads a changed file that mutation mutates.
///   The failure of any other pack stops no mutant of this change.
/// - The line base of the run is valid, and each file that a pack mutates is readable inside
///   the repository, as mutant generation requires.
/// - No code uses a changed test file: that is a not-run that needs a waiver.
/// - mutation.json is valid, as a finished check requires.
/// - The saved result is readable and well formed, and it needs no test, explanation or
///   waiver. Its explained survivors are within the cap of a run.
/// - explained.json holds exactly what a passing check writes for the saved result and
///   mutation.json. So no file is there without an explained survivor or without a saved
///   result, and no explanation is new.
///
/// A repeated failure checked nothing, so explained.json stays as it is, also on a refusal.
///
/// `key` is the key of this call's inputs, when the call computed it. The key needs every
/// asset, so a failed asset read of the key leaves `None`. Then nothing tells whether the
/// saved result is of this tree, and the tool error counts none of its mutants.
pub(super) fn failed(
    ctx: &Ctx,
    packs: &[Pack],
    pack: &Pack,
    failure: InitFailure,
    held: &Held,
    key: Option<&str>,
) -> Result<Checked, PackError> {
    let LoadFailure {
        stage,
        error: refusal,
    } = match failure {
        InitFailure::Plain(refusal) => return Err(refusal),
        InitFailure::Repeated(failure) => failure,
    };
    held.keeps_list.set(true);
    if adlc_mutator::pending(ctx.top, held.state)
        .map_err(engine_error)?
        .is_some()
    {
        return Err(refusal);
    }
    held.watched.unchanged(ctx.top, "mutation")?;
    let mut changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, held.base)?;
    if changed.snapshot()? != *held.before {
        return Err(error(
            "Files changed while the built-in mutator loaded. Restore them, then call done again.",
        )
        .with_cause("code-changed"));
    }
    let marked = adlc_signals::generated_paths(ctx.top, held.base, &changed.paths);
    let support = non_production_rules(ctx.top, held.base, &ctx.verification);
    // The checks of mutant generation, which a failed asset read comes before: the line base
    // of the run is valid, and each file that a pack mutates is readable in the repository.
    let paths = changed.paths.clone();
    let lines = lines_to_mutate(
        ctx,
        packs,
        &mut changed,
        &paths,
        &marked,
        &support,
        held.ci_only,
    )?;
    let mut reads_a_changed_file = false;
    for candidate in packs {
        for (file, lines) in &lines {
            if owned_input(ctx.top, candidate, file, lines.clone())?.is_some() {
                reads_a_changed_file |= candidate.id == pack.id;
            }
        }
    }
    if !has_mutator(pack) || !reads_a_changed_file {
        return Err(refusal);
    }
    let tests: Vec<String> = paths
        .iter()
        .filter(|file| is_test(packs, file))
        .cloned()
        .collect();
    let used = crate::test_imports::used_by_code(ctx.top, &tests, |file| {
        !is_test(packs, file) && packs.iter().any(|pack| pack.owns(file))
    })?;
    if !used.is_empty() {
        return Err(refusal);
    }
    let notes = explanations(ctx)?;
    let mut explained = Vec::new();
    let (mut completed, mut pending) = (0, 0);
    if let Some(saved) = saved_result(held.state)? {
        if !well_formed(&saved)
            || !unexplained(ctx, &saved)?.is_empty()
            || ordinary_not_run(&saved).is_some()
        {
            return Err(refusal);
        }
        explained = super::explained(&notes, &saved);
        explained_within_cap(&explained)?;
        // Only the saved run of this key holds mutants of this tree. An outcome counts as
        // completed only when a later call would keep it.
        if key.is_some_and(|key| resumes(Some(&saved), key)) {
            for mutant in saved["mutants"].as_array().into_iter().flatten() {
                if mutant["outcome"] != "pending" && related::verified_kill(&saved, mutant) {
                    completed += 1;
                } else {
                    pending += 1;
                }
            }
        }
    }
    if !lists(held.state, &explained) {
        return Err(refusal);
    }
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    Ok(Checked::ToolError {
        evidence: MutationToolError {
            schema: MUTATION_TOOL_ERROR_SCHEMA.into(),
            kind: MutationToolErrorKind::BuiltinMutatorInit,
            stage,
            pack: pack.id.clone(),
            attempts: 2,
            reason: MUTATION_TOOL_ERROR_REASON.into(),
            tree,
            restoration_verified: true,
            prior_completed: completed,
            prior_pending: pending,
        },
        error: refusal,
    })
}

/// Whether explained.json in `state` holds exactly what a passing check writes for
/// `explained`. Such a check writes no file for an empty list.
fn list_matches(bytes: Option<&[u8]>, explained: &[Value]) -> bool {
    match bytes {
        Some(bytes) => !explained.is_empty() && bytes == explained_text(explained).as_bytes(),
        None => explained.is_empty(),
    }
}

fn lists(state: &Path, explained: &[Value]) -> bool {
    match fs::read(state.join("explained.json")) {
        Ok(bytes) => list_matches(Some(&bytes), explained),
        Err(e) if e.kind() == ErrorKind::NotFound => list_matches(None, explained),
        Err(_) => false,
    }
}

/// Saved mutation evidence. The check rejects symlinks and never writes these files.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SavedRecords {
    result: Option<Vec<u8>>,
    explained: Option<Vec<u8>>,
}

impl SavedRecords {
    pub(super) fn read(state: &Path) -> Result<Self, PackError> {
        match fs::symlink_metadata(state) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Self {
                    result: None,
                    explained: None,
                });
            }
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(super::error(
                    "The mutation state is not a regular directory.",
                ));
            }
            Err(error) => {
                return Err(super::error(format!(
                    "Cannot inspect mutation state: {error}."
                )));
            }
        }
        fn read_one(state: &Path, name: &str) -> Result<Option<Vec<u8>>, PackError> {
            let path = state.join(name);
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
                Ok(metadata) if metadata.file_type().is_file() => {
                    const MAX_BYTES: u64 = 32 * 1024 * 1024;
                    if metadata.len() > MAX_BYTES {
                        return Err(super::error(format!(
                            "Saved mutation {name} is too large to verify safely."
                        )));
                    }
                    let file = fs::File::open(&path).map_err(|error| {
                        super::error(format!("Cannot read saved mutation {name}: {error}."))
                    })?;
                    let mut bytes = Vec::new();
                    file.take(MAX_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|error| {
                            super::error(format!("Cannot read saved mutation {name}: {error}."))
                        })?;
                    if bytes.len() as u64 > MAX_BYTES {
                        return Err(super::error(format!(
                            "Saved mutation {name} is too large to verify safely."
                        )));
                    }
                    Ok(Some(bytes))
                }
                Ok(_) => Err(super::error(format!(
                    "Saved mutation {name} is not a regular file."
                ))),
                Err(error) => Err(super::error(format!(
                    "Cannot inspect saved mutation {name}: {error}."
                ))),
            }
        }
        Ok(Self {
            result: read_one(state, "result.json")?,
            explained: read_one(state, "explained.json")?,
        })
    }

    pub(super) fn any(&self) -> bool {
        self.result.is_some() || self.explained.is_some()
    }

    pub(super) fn unchanged(&self, state: &Path) -> Result<(), PackError> {
        if Self::read(state)? != *self {
            return Err(PackError::new(
                "The saved mutation result or explanations changed during preflight.",
                "Inspect and restore the original mutation evidence before continuing.",
            )
            .with_cause("mutation-evidence-changed"));
        }
        Ok(())
    }

    /// The same saved-result and explanation rules as a confirmed tool error, without
    /// accepting any unexplained survivor or an ordinary not-run condition.
    pub(super) fn validate(&self, ctx: &Ctx, state: &Path) -> Result<(), PackError> {
        for name in ["mutation.json", adlc_evidence::run_data::RUN_RECORD] {
            let path = format!(".adlc/changes/{}/{name}", ctx.folder);
            crate::test_record::no_symlink(ctx.top, &path)?;
            match fs::symlink_metadata(ctx.top.join(&path)) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Ok(metadata) if metadata.file_type().is_file() => {}
                Ok(_) => {
                    return Err(super::error(format!(
                        "Run data `{path}` is not a regular file."
                    )));
                }
                Err(error) => {
                    return Err(super::error(format!(
                        "Cannot inspect run data `{path}`: {error}."
                    )));
                }
            }
        }
        let notes = explanations(ctx)?;
        let mut explained = Vec::new();
        if let Some(bytes) = &self.result {
            let saved: Value = serde_json::from_slice(bytes)
                .map_err(|error| super::error(format!("Invalid mutation result: {error}.")))?;
            if !well_formed(&saved) {
                return Err(super::error(
                    "The saved mutation result is not well formed.",
                ));
            }
            if !unexplained(ctx, &saved)?.is_empty() {
                return Err(PackError::new(
                    "The saved mutation result has unexplained survivors.",
                    "Add tests or valid explanations, then call done again.",
                )
                .with_cause("mutants-survived"));
            }
            if let Some(reason) = ordinary_not_run(&saved) {
                return Err(PackError::new(
                    format!("The saved mutation result did not run: {reason}"),
                    "Resolve the original not-run condition before retrying mutation.",
                ));
            }
            explained = super::explained(&notes, &saved);
            explained_within_cap(&explained)?;
        }
        if !list_matches(self.explained.as_deref(), &explained) {
            return Err(PackError::new(
                "The saved mutation explanations do not match the result and mutation notes.",
                "Inspect and restore the original mutation evidence before continuing.",
            ));
        }
        self.unchanged(state)
    }
}

/// Whether `pack` has a mutator: rules and at least one grammar. A pack without one loads an
/// empty engine, which mutates nothing.
fn has_mutator(pack: &Pack) -> bool {
    pack.rules.is_some() && !pack.grammars.is_empty()
}

/// The outcomes that a saved mutant can have.
const OUTCOMES: [&str; 6] = [
    "pending", "killed", "survived", "timeout", "unviable", "invalid",
];

/// Whether `saved` has the fields that every version of the check wrote, with their types.
/// The checks of a saved result read these fields, and they read a missing or mistyped
/// field as "nothing to report". So a result without them proves nothing.
fn well_formed(saved: &Value) -> bool {
    let text = |value: &Value| value.as_str().is_some_and(|text| !text.is_empty());
    saved["schema"] == "adlc.mutation-result/1"
        && text(&saved["key"])
        && saved["mutants"].as_array().is_some_and(|mutants| {
            mutants.iter().all(|mutant| {
                text(&mutant["id"])
                    && text(&mutant["file"])
                    && mutant["outcome"]
                        .as_str()
                        .is_some_and(|outcome| OUTCOMES.contains(&outcome))
            })
        })
        && saved["skipped"].as_array().is_some_and(|skipped| {
            skipped.iter().all(|entry| {
                text(&entry["file"])
                    && text(&entry["reason"])
                    && (entry["reason"] != crate::test_imports::USED_REASON
                        || text(&entry["usedBy"]))
            })
        })
        // Only a result without mutants has a reason for their absence.
        && (saved["noMutants"].is_null()
            || text(&saved["noMutants"])
                && saved["mutants"].as_array().is_some_and(Vec::is_empty))
}
