//! Running the measurement command of a practice (contract §11.2, "Practices",
//! "Running a measurement").
//!
//! The core runs the practice's command once per side per trial. The `head` side runs in the
//! working tree. The `base` side runs in an export of the run base with the checkout's installed
//! dependencies and the head's version of every proof file. The command writes one result file.
//! The core reads only that file, and the pure verdict decides.
use crate::{
    PackError,
    base_proof::{BaseExport, Temp, resolve_commit},
    changes, command,
    external::{ADDED_TARGET, FILES_TARGET, TargetEntry},
    external::{Files, Measure},
    measure_verdict::{self, Trial, Verdict},
};
use adlc_evidence::measure::{BaseMode, MAX_NAME_CHARS, MAX_RESULT_BYTES, Measurement};
use adlc_paths::glob;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Duration,
};

/// The environment variables that the core sets for the measurement command.
pub const ENV_SIDE: &str = "ADLC_MEASURE_SIDE";
pub const ENV_TRIAL: &str = "ADLC_MEASURE_TRIAL";
pub const ENV_TARGETS: &str = "ADLC_MEASURE_TARGETS";
pub const ENV_OUT: &str = "ADLC_MEASURE_OUT";

/// The reason that a practice passes when the change gives it no target.
pub const NOTHING_TO_MEASURE: &str = "nothing to measure";

/// The file name of a result inside `ADLC_MEASURE_OUT`'s folder.
const RESULT_NAME: &str = "result.json";

/// One result file that a command wrote, as the core read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultFile {
    pub side: &'static str,
    /// The trial number, from 1.
    pub trial: usize,
    pub bytes: Vec<u8>,
}

/// What the measurement of one practice gave.
#[derive(Debug)]
pub struct Measured {
    pub verdict: Verdict,
    pub targets: Vec<String>,
    /// The proof files that the base side got from the head.
    pub overlay: Vec<String>,
    /// Every result file that a command wrote, valid or not.
    pub files: Vec<ResultFile>,
    /// The end of the output of a command that did not exit with code 0. Data from the
    /// repository's command, not scrubbed.
    pub failed_output: Option<FailedOutput>,
}

/// The end of the output of a measurement command that did not exit with code 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedOutput {
    pub side: &'static str,
    /// The last bytes of stdout and stderr, in the order that the command wrote them.
    pub tail: String,
}

/// The result of [`measure`].
#[derive(Debug)]
pub enum Ran {
    Measured(Box<Measured>),
    /// No target matches the change and the plan adds none. The command did not run, and the
    /// practice passes with the reason [`NOTHING_TO_MEASURE`].
    NothingToMeasure,
    /// The measurement could not start. The text names the cause and the next action.
    Inconclusive(String),
}

fn error(message: impl Into<String>, next: impl Into<String>) -> PackError {
    PackError::new(message, next)
}

pub(crate) fn exit_text(exit: command::Exit, timeout: Duration) -> String {
    match exit {
        command::Exit::Code(code) => format!("exited with code {code}"),
        command::Exit::Signal => "was stopped by a signal".into(),
        command::Exit::TimedOut => {
            format!("did not finish within {} seconds", timeout.as_secs())
        }
    }
}

/// The paths that differ between two commits, and which of them the later commit deletes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Every changed path, deletions included, sorted.
    pub paths: Vec<String>,
    /// The changed paths that the later commit does not have.
    pub deleted: BTreeSet<String>,
    /// The paths that the change adds: git status `A`, and the new path of a rename that changed
    /// the file. A pure rename adds nothing.
    pub added: BTreeSet<String>,
}

impl Changes {
    /// The changed paths that the later commit still has.
    pub fn alive(&self) -> impl Iterator<Item = &String> {
        self.paths
            .iter()
            .filter(|path| !self.deleted.contains(*path))
    }
}

/// The paths that differ between `base` and `head`, deletions included, sorted.
pub fn changed_between(top: &Path, base: &str, head: &str) -> Result<Vec<String>, PackError> {
    Ok(changes_between(top, base, head)?.paths)
}

/// [`changed_between`] with the deleted paths named.
pub fn changes_between(top: &Path, base: &str, head: &str) -> Result<Changes, PackError> {
    let out = changes::git(
        top,
        &[
            "diff",
            "--name-status",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            base,
            head,
            "--",
        ],
    )?;
    if !out.status.success() {
        return Err(error(
            format!("Git {}.", changes::git_stopped(&out)),
            "Fetch the run base's objects, then call done again.",
        ));
    }
    let mut fields = out
        .stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut found = Changes::default();
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        if status.starts_with(b"D") {
            found.deleted.insert(path.to_owned());
        }
        found.paths.push(path.to_owned());
    }
    found.paths.sort();
    found.paths.dedup();
    found.added = added_between(top, base, head)?;
    Ok(found)
}

/// The paths that the change from `base` to `head` adds. A rename that changed the file counts
/// as an addition of its new path, because the file is not the one that the base had.
fn added_between(top: &Path, base: &str, head: &str) -> Result<BTreeSet<String>, PackError> {
    let out = changes::git(
        top,
        &[
            "diff",
            "--name-status",
            "-z",
            "-M",
            "--no-ext-diff",
            base,
            head,
            "--",
        ],
    )?;
    if !out.status.success() {
        return Err(error(
            format!("Git {}.", changes::git_stopped(&out)),
            "Fetch the run base's objects, then call done again.",
        ));
    }
    let mut fields = out
        .stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut added = BTreeSet::new();
    while let Some(status) = fields.next() {
        // A rename or a copy names two paths, the old one and the new one.
        let paths = if matches!(status.first(), Some(b'R' | b'C')) {
            [fields.next(), fields.next()]
        } else {
            [fields.next(), None]
        };
        let new = paths[1].or(paths[0]);
        let Some(Ok(new)) = new.map(std::str::from_utf8) else {
            continue;
        };
        let pure = status.starts_with(b"R") && status.get(1..) == Some(b"100".as_slice());
        if status == b"A" || (matches!(status.first(), Some(b'R' | b'C')) && !pure) {
            added.insert(new.to_owned());
        }
    }
    Ok(added)
}

fn matches_any(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|pattern| glob::matches(pattern, path))
}

/// The targets that one entry gives for the change: its `run` list, with `{files}` and `{added}`
/// expanded. Empty when no changed path matches the entry. A path that an `exclude` glob matches
/// matches no entry.
fn entry_targets(entry: &TargetEntry, changed: &Changes) -> BTreeSet<String> {
    let mut targets = BTreeSet::new();
    if !changed.paths.iter().any(|path| entry.matches(path)) {
        return targets;
    }
    for run in &entry.run {
        if run == FILES_TARGET {
            targets.extend(changed.alive().filter(|path| entry.matches(path)).cloned());
        } else if run == ADDED_TARGET {
            targets.extend(
                changed
                    .added
                    .iter()
                    .filter(|path| entry.matches(path))
                    .cloned(),
            );
        } else {
            targets.insert(run.clone());
        }
    }
    targets
}

/// The targets of a run: the `run` list of every entry that a changed path matches, and the
/// `added` targets, sorted and without repeats. The run entry `{files}` stands for the changed
/// paths that the entry matches and that the change does not delete, and `{added}` for those that
/// it adds, one target each.
pub fn targets_of(measure: &Measure, changed: &Changes, added: &BTreeSet<String>) -> Vec<String> {
    let mut targets: BTreeSet<String> = added.clone();
    for entry in &measure.targets {
        targets.extend(entry_targets(entry, changed));
    }
    targets.into_iter().collect()
}

/// The targets that the `measure.targets` entries give for the change, each with the changed
/// paths that raise it. A literal `run` target is raised by every changed path that the entry
/// matches, `{files}` by the path itself while the change keeps it, and `{added}` by the path
/// itself when the change adds it. Records add no target here.
pub fn raised_by(measure: &Measure, changed: &Changes) -> BTreeMap<String, BTreeSet<String>> {
    let mut raised: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in &measure.targets {
        for path in changed.paths.iter().filter(|path| entry.matches(path)) {
            for run in &entry.run {
                let target = if run == FILES_TARGET {
                    if changed.deleted.contains(path) {
                        continue;
                    }
                    path
                } else if run == ADDED_TARGET {
                    if !changed.added.contains(path) {
                        continue;
                    }
                    path
                } else {
                    run
                };
                raised
                    .entry(target.clone())
                    .or_default()
                    .insert(path.clone());
            }
        }
    }
    raised
}

/// The targets that the files that a plan names give, each with the files that raise it. A
/// planned file may be new, so `{files}` and `{added}` both give the file itself.
pub fn planned_targets(
    measure: &Measure,
    planned: &BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<String>> {
    let paths: Vec<String> = planned.iter().cloned().collect();
    raised_by(
        measure,
        &Changes {
            paths,
            added: planned.clone(),
            ..Default::default()
        },
    )
}

/// The targets that one `judge` entry may have judged (contract §11.2, "A judgment per target").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    /// The index of the entry in `measure.targets`.
    pub entry: usize,
    /// The changed paths, sorted.
    pub targets: Vec<String>,
}

/// The candidates of each `judge` entry that has any. A target is a candidate of an entry only
/// when it is a changed path that the entry's `{files}` or `{added}` gives, and nothing else
/// selects it: not an entry without `judge`, not a literal `run` target, not a record, and not
/// an earlier `judge` entry. Everything else is kept without a judgment.
pub fn judged_candidates(
    measure: &Measure,
    changed: &Changes,
    added: &BTreeSet<String>,
    extra: &BTreeSet<String>,
) -> Vec<Judged> {
    let mut fixed: BTreeSet<String> = added.union(extra).cloned().collect();
    for entry in measure.targets.iter().filter(|entry| entry.judge.is_none()) {
        fixed.extend(entry_targets(entry, changed));
    }
    // The literal targets of every `judge` entry, also a later one, are fixed before any
    // judgment is chosen: a judgment never drops a path that another entry names literally.
    for entry in measure.targets.iter().filter(|entry| entry.judge.is_some()) {
        fixed.extend(
            entry
                .run
                .iter()
                .filter(|run| *run != FILES_TARGET && *run != ADDED_TARGET)
                .cloned(),
        );
    }
    let mut taken = BTreeSet::new();
    let mut out = Vec::new();
    for (index, entry) in measure.targets.iter().enumerate() {
        if entry.judge.is_none() {
            continue;
        }
        let candidates: Vec<String> = entry_targets(entry, changed)
            .into_iter()
            .filter(|target| !fixed.contains(target) && !taken.contains(target))
            .collect();
        taken.extend(candidates.iter().cloned());
        if !candidates.is_empty() {
            out.push(Judged {
                entry: index,
                targets: candidates,
            });
        }
    }
    out
}

/// The targets that a measurement gets: [`targets_of`] and the `extra` targets that records add,
/// sorted and without repeats. The core and the gate both take the targets from here.
pub fn run_targets(
    measure: &Measure,
    changed: &Changes,
    added: &BTreeSet<String>,
    extra: &BTreeSet<String>,
) -> Vec<String> {
    let mut targets = targets_of(measure, changed, added);
    targets.extend(extra.iter().cloned());
    targets.sort();
    targets.dedup();
    targets
}

/// The changed paths under `files.paths` and `files.registries`.
pub fn overlay_paths(files: Option<&Files>, changed: &Changes) -> Vec<String> {
    let Some(files) = files else {
        return Vec::new();
    };
    changed
        .paths
        .iter()
        .filter(|path| matches_any(&files.paths, path) || matches_any(&files.registries, path))
        .cloned()
        .collect()
}

/// Whether a tracked file of the working tree differs from the index or HEAD.
pub(crate) fn tracked_changes(top: &Path) -> Result<bool, PackError> {
    let out = changes::git(top, &["status", "--porcelain", "--untracked-files=no"])?;
    if !out.status.success() {
        return Err(error(
            format!("Git {}.", changes::git_stopped(&out)),
            "Repair the checkout, then call done again.",
        ));
    }
    Ok(!out.stdout.is_empty())
}

/// Read the result file that a command wrote.
fn read_result(file: &Path) -> Result<(Vec<u8>, Measurement), String> {
    let meta = std::fs::symlink_metadata(file).map_err(|_| {
        format!(
            "The command wrote no result file. It must write {ENV_OUT}, a regular file of valid JSON"
        )
    })?;
    if !meta.is_file() {
        return Err("The result file is not a regular file".into());
    }
    if meta.len() > MAX_RESULT_BYTES as u64 {
        return Err(format!(
            "The result file has {} bytes. The limit is {MAX_RESULT_BYTES}",
            meta.len()
        ));
    }
    let bytes =
        std::fs::read(file).map_err(|e| format!("The core could not read the result file: {e}"))?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| "The result file is not UTF-8 text".to_owned())?;
    let measurement =
        Measurement::parse(text).map_err(|e| format!("The result file is not valid: {e}"))?;
    Ok((bytes, measurement))
}

/// Run `measure` for the change from `base` to `HEAD` at `top`. The working tree must equal
/// HEAD. `added` are the targets that the plan's records add.
///
/// A command that fails, a result that is not valid and a tree that changes while a command
/// runs give a verdict of `inconclusive`. The core never falls back to a head-only run when
/// the practice asks for the base side too.
pub fn measure(
    top: &Path,
    base: &str,
    measure: &Measure,
    files: Option<&Files>,
    added: &BTreeSet<String>,
) -> Result<Ran, PackError> {
    measure_with(
        top,
        base,
        measure,
        files,
        added,
        &BTreeSet::new(),
        &BTreeSet::new(),
    )
}

/// [`measure`] with `extra` targets that the command also gets, as if a changed file had named
/// them. They are not added targets. The `dropped` targets, which a judgment left out, are not
/// measured.
pub fn measure_with(
    top: &Path,
    base: &str,
    measure: &Measure,
    files: Option<&Files>,
    added: &BTreeSet<String>,
    extra: &BTreeSet<String>,
    dropped: &BTreeSet<String>,
) -> Result<Ran, PackError> {
    measure_inner(top, base, measure, files, added, extra, dropped, None)
}

/// [`measure_with`] for a checkout that holds uncommitted work. `snapshot` is a commit of the
/// working tree (it need not be a descendant of anything the run knows): the change that the
/// command measures is the change from `base` to it, the head side runs in the checkout as it
/// is, and the pack's own files come from the snapshot. A command may not change a tracked file
/// of the checkout, as in the core's own measurement, and the core checks that against the
/// state before it ran.
#[allow(clippy::too_many_arguments)]
pub fn measure_working_tree(
    top: &Path,
    base: &str,
    snapshot: &str,
    measure: &Measure,
    files: Option<&Files>,
    added: &BTreeSet<String>,
    extra: &BTreeSet<String>,
    dropped: &BTreeSet<String>,
) -> Result<Ran, PackError> {
    measure_inner(
        top,
        base,
        measure,
        files,
        added,
        extra,
        dropped,
        Some(snapshot),
    )
}

/// A digest of the tracked changes of the checkout against `HEAD`, content included.
fn tracked_digest(top: &Path) -> Result<String, PackError> {
    let out = changes::git(top, &["diff", "--no-ext-diff", "--binary", "HEAD", "--"])?;
    if !out.status.success() {
        return Err(error(
            format!("Git {}.", changes::git_stopped(&out)),
            "Repair the checkout, then run the command again.",
        ));
    }
    Ok(adlc_evidence::sha256(&out.stdout))
}

#[allow(clippy::too_many_arguments)]
fn measure_inner(
    top: &Path,
    base: &str,
    measure: &Measure,
    files: Option<&Files>,
    added: &BTreeSet<String>,
    extra: &BTreeSet<String>,
    dropped: &BTreeSet<String>,
    working: Option<&str>,
) -> Result<Ran, PackError> {
    let base = resolve_commit(top, base)?;
    let head = resolve_commit(top, "HEAD")?;
    // The tree that the measurement compares with the base: HEAD, or the working tree.
    let measured = match working {
        Some(snapshot) => resolve_commit(top, snapshot)?,
        None => head.clone(),
    };
    let before = working.map(|_| tracked_digest(top)).transpose()?;
    let changed = changes_between(top, &base, &measured)?;
    let mut targets = run_targets(measure, &changed, added, extra);
    targets.retain(|target| !dropped.contains(target));
    if targets.is_empty() {
        return Ok(Ran::NothingToMeasure);
    }
    if let Some(bad) = targets.iter().find(|target| {
        target.chars().count() > MAX_NAME_CHARS || target.chars().any(char::is_control)
    }) {
        return Ok(Ran::Inconclusive(format!(
            "The target `{}` is not a name that a result file can hold: a target has 1 to {MAX_NAME_CHARS} characters and no control character. Rename the changed file, or narrow `measure.targets` so that `{{files}}` leaves it out, then run the measurement again.",
            bad.escape_debug()
        )));
    }
    let overlay = overlay_paths(files, &changed);
    let both = measure.rules.base == BaseMode::Overlay;
    let timeout = Duration::from_secs(measure.timeout_seconds);

    let export = if both {
        match BaseExport::new(top, &base, &measured, &overlay).and_then(|export| {
            if !overlay.is_empty() {
                export.overlay(&overlay)?;
            }
            Ok(export)
        }) {
            Ok(export) => Some(export),
            Err(failed) => {
                return Ok(Ran::Inconclusive(format!(
                    "The core could not build the base side of the measurement: {} {}",
                    failed.message, failed.next
                )));
            }
        }
    } else {
        None
    };
    let temp = if export.is_none() {
        Some(Temp::new()?)
    } else {
        None
    };
    let folder = |name: &str| -> Result<PathBuf, PackError> {
        match (&export, &temp) {
            (Some(export), _) => export.folder(name),
            (None, Some(temp)) => {
                let path = temp.0.join(name);
                std::fs::create_dir(&path).map_err(|e| {
                    error(
                        format!("Cannot create a measurement folder: {e}."),
                        "Make the temporary folder writable, then call done again.",
                    )
                })?;
                Ok(path)
            }
            (None, None) => unreachable!("one of the two exists"),
        }
    };
    let targets_file = folder("targets")?.join("targets.txt");
    std::fs::write(&targets_file, targets.join("\n") + "\n").map_err(|e| {
        error(
            format!("Cannot write the measurement targets: {e}."),
            "Make the temporary folder writable, then call done again.",
        )
    })?;

    // The command runs the run base's copy of the pack's own files on both sides.
    let names_pack =
        match crate::pack_files::names_pack_path(&measure.command, &measure.pack_dir, top) {
            Ok(names) => names,
            Err(reason) => return Ok(Ran::Inconclusive(reason)),
        };
    let mut guard = None;
    let command_line = if names_pack {
        let exported = folder("pack-files")?;
        let pack_from = if working.is_some() { &measured } else { &base };
        if let Err(reason) = crate::pack_files::export(top, pack_from, &measure.pack_dir, &exported)
        {
            return Ok(Ran::Inconclusive(format!(
                "{reason} The measurement command runs the pack's files from the run base."
            )));
        }
        match crate::pack_files::Guarded::new(&exported) {
            Ok(guarded) => guard = Some(guarded),
            Err(reason) => return Ok(Ran::Inconclusive(reason)),
        }
        crate::pack_files::rewrite(&measure.command, &measure.pack_dir, &exported, top)
    } else {
        measure.command.clone()
    };
    let guarded = |guard: &Option<crate::pack_files::Guarded>| {
        guard
            .as_ref()
            .map_or(Ok(()), crate::pack_files::Guarded::verify)
    };

    let rules = &measure.rules;
    let first = rules.trials.first as usize;
    let most = first + rules.trials.on_fail as usize;
    let mut trials: Vec<Trial> = Vec::new();
    let mut written: Vec<ResultFile> = Vec::new();
    let mut verdict = None;
    let mut failed_output = None;
    'trials: for number in 1..=most {
        let mut sides: Vec<(&'static str, PathBuf)> = Vec::new();
        if let Some(export) = &export {
            sides.push(("base", export.path()));
        }
        sides.push(("head", top.to_path_buf()));
        let mut trial = Trial {
            base: Err("The practice has no base side".into()),
            head: Err("not run".into()),
        };
        let mut stop = false;
        for (side, dir) in sides {
            if let Err(reason) = guarded(&guard) {
                return Ok(Ran::Inconclusive(reason));
            }
            let out = folder(&format!("out-{side}-{number}"))?;
            let file = out.join(RESULT_NAME);
            let number_text = number.to_string();
            let env: Vec<(&str, &OsStr)> = vec![
                (ENV_SIDE, OsStr::new(side)),
                (ENV_TRIAL, OsStr::new(&number_text)),
                (ENV_OUT, file.as_os_str()),
                (ENV_TARGETS, targets_file.as_os_str()),
            ];
            let limits = command::Limits {
                kind: command::Kind::Other,
                id: "measure".into(),
                timeout,
                tail_bytes: 4096,
                log: None,

                git_config: Default::default(),
            };
            let outcome: Result<Measurement, String> = match command::run_with_env(
                &dir,
                &command_line,
                &limits,
                &env,
            ) {
                Err(failed) => Err(format!(
                    "The measurement command did not start on the {side} side: {}",
                    failed.message
                )),
                Ok(ran) if !ran.passed() => {
                    failed_output = Some(FailedOutput {
                        side,
                        tail: ran.tail,
                    });
                    Err(format!(
                        "The measurement command {} on the {side} side",
                        exit_text(ran.exit, timeout)
                    ))
                }
                Ok(_) => {
                    let tree_moved = if side == "head" {
                        match &before {
                            Some(before) => tracked_digest(top)? != *before,
                            None => tracked_changes(top)?,
                        }
                    } else {
                        export
                            .as_ref()
                            .is_some_and(|export| export.verify_tree(&overlay, true).is_err())
                    };
                    // A command that commits leaves a clean tree and a new HEAD.
                    let head_moved = resolve_commit(top, "HEAD")? != head;
                    if tree_moved {
                        Err(format!(
                            "The measurement command changed a tracked file on the {side} side"
                        ))
                    } else if head_moved {
                        Err(format!(
                            "The measurement command moved HEAD of the checkout while it ran on the {side} side"
                        ))
                    } else {
                        match read_result(&file) {
                            Ok((bytes, measurement)) => {
                                written.push(ResultFile {
                                    side,
                                    trial: number,
                                    bytes,
                                });
                                Ok(measurement)
                            }
                            Err(reason) => Err(format!("{reason} (the {side} side)")),
                        }
                    }
                }
            };
            stop |= outcome.is_err();
            if side == "base" {
                trial.base = outcome;
            } else {
                trial.head = outcome;
            }
        }
        trials.push(trial);
        if stop {
            break 'trials;
        }
        if number == first || number == most {
            let now = measure_verdict::verdict(rules, &targets, added, &trials);
            // Only a `fail` that more trials are left for runs them.
            if number == most || now.outcome != measure_verdict::Outcome::Fail {
                verdict = Some(now);
                break 'trials;
            }
        }
    }
    if let Err(reason) = guarded(&guard) {
        return Ok(Ran::Inconclusive(reason));
    }
    let verdict =
        verdict.unwrap_or_else(|| measure_verdict::verdict(rules, &targets, added, &trials));
    Ok(Ran::Measured(Box::new(Measured {
        verdict,
        targets,
        overlay,
        files: written,
        failed_output,
    })))
}
