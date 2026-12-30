//! Pack loading and workflow policy; parsing and mutation stay in the engine.
use crate::{
    PackError, changes,
    command::{self, Exit, Kind, Limits},
    config,
    manifest::{self, Pack},
    static_commands::Resolver,
    steps::{Ctx, Verdict},
    test_record::{self, Record},
};
use adlc_mutator::{
    Generated, Grammar, Input, Mutant, Mutator, MutatorError, RunResult, Runner, TestSelection,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A fresh mutation run needs the owner's decision before it can start mutants.
pub const RUNAWAY_CAUSE: &str = "mutation-runaway";
/// The run-folder file that names a tree. When it exists, mutation keeps only the changed lines
/// that also differ from that tree: a resolution round mutates only the lines that the
/// conflict resolution added (contract §6, "Conflict resolutions after the certificate").
pub const LINE_BASE_FILE: &str = "mutation-line-base";

/// `lines` without the lines that equal the tree in [`LINE_BASE_FILE`], when the file exists.
fn only_since_line_base<'a>(
    ctx: &Ctx,
    mut lines: BTreeMap<&'a String, Option<BTreeSet<usize>>>,
) -> Result<BTreeMap<&'a String, Option<BTreeSet<usize>>>, PackError> {
    let tree = match std::fs::read_to_string(ctx.run_dir.join(LINE_BASE_FILE)) {
        Ok(text) => text.trim().to_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(lines),
        Err(e) => return Err(error(format!("Cannot read {LINE_BASE_FILE}: {e}."))),
    };
    if !adlc_evidence::object_id(&tree) {
        return Err(error(format!(
            "{LINE_BASE_FILE} does not name a git object."
        )));
    }
    for (file, kept) in lines.iter_mut() {
        let since = changes::changed_lines(ctx.top, &tree, file)?;
        *kept = match (kept.take(), since) {
            (Some(all), Some(since)) => Some(all.intersection(&since).copied().collect()),
            (None, since) => since,
            (all, None) => all,
        };
    }
    Ok(lines)
}

fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Fix the pack or restore the affected files, then call done again.",
    )
}
fn engine_error(e: MutatorError) -> PackError {
    PackError::new(e.message, e.next)
}
fn safe_file(top: &Path, name: &str) -> Result<PathBuf, PackError> {
    if name.is_empty()
        || name.contains(['\\', ':'])
        || name.split('/').any(|part| ["", ".", ".."].contains(&part))
    {
        return Err(error(format!("Invalid relative file `{name}`.")));
    }
    let path = top.join(name);
    let canonical = path
        .canonicalize()
        .map_err(|e| error(format!("Cannot read `{name}`: {e}.")))?;
    if !canonical.starts_with(top.canonicalize().map_err(|e| error(e.to_string()))?) {
        return Err(error(format!("File `{name}` leaves its folder.")));
    }
    Ok(path)
}
fn load(
    pack: &Pack,
    read: impl FnMut(&str) -> Result<Vec<u8>, PackError>,
) -> Result<Mutator, PackError> {
    load_staged(pack, read).map_err(|failure| failure.error)
}
/// [`load`], with the stage of a failure: the read of an asset, or the engine's load.
fn load_staged(
    pack: &Pack,
    mut read: impl FnMut(&str) -> Result<Vec<u8>, PackError>,
) -> Result<Mutator, LoadFailure> {
    let engine = |e| LoadFailure::engine(engine_error(e));
    // Packs may supply checks before mutation data. An empty engine reports
    // their selected files as unmatched instead of claiming mutation coverage.
    let Some(rules) = pack.rules.as_ref().filter(|_| !pack.grammars.is_empty()) else {
        return Mutator::load(Vec::new(), r#"{"schema":"adlc.rules/1","rules":[]}"#)
            .map_err(engine);
    };
    let rules = String::from_utf8(read(rules).map_err(LoadFailure::asset)?)
        .map_err(|e| LoadFailure::engine(error(e.to_string())))?;
    let grammars = pack
        .grammars
        .iter()
        .map(|g| {
            Ok(Grammar {
                name: g.wasm.clone(),
                files: g.files.clone(),
                bytes: read(&g.wasm).map_err(LoadFailure::asset)?,
            })
        })
        .collect::<Result<Vec<_>, LoadFailure>>()?;
    Mutator::load(grammars, &rules).map_err(engine)
}
pub fn load_dir(dir: &Path) -> Result<(Pack, Mutator), PackError> {
    let id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| error("The pack folder needs a UTF-8 name."))?;
    let text = fs::read_to_string(dir.join("pack.json")).map_err(|e| error(e.to_string()))?;
    let pack = manifest::parse(id, &text)?;
    let engine = load(&pack, |name| {
        fs::read(safe_file(dir, name)?).map_err(|e| error(e.to_string()))
    })?;
    Ok((pack, engine))
}
pub fn builtin(id: &str) -> Result<Mutator, PackError> {
    let pack = manifest::builtin()?
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| error(format!("Unknown built-in pack `{id}`.")))?;
    load(pack, |name| builtin_asset(pack, name))
}
fn builtin_asset(pack: &Pack, name: &str) -> Result<Vec<u8>, PackError> {
    manifest::builtin_file(&pack.id, name)
        .map(Vec::from)
        .ok_or_else(|| error(format!("Pack `{}` has no embedded `{name}`.", pack.id)))
}
struct CommandRunner<'a> {
    top: &'a Path,
    command: &'a str,
    related: BTreeMap<String, String>,
    packs: &'a [Pack],
    log: Option<PathBuf>,
    setup_error: Option<PackError>,
    killing_file: Option<adlc_mutator::TestFile>,
    /// The test whose failed-test line the last mutant printed, with its command.
    killing_test: Option<adlc_mutator::KillingTest>,
    syntax_check: Option<adlc_mutator::SyntaxCheck>,
    rechecks: incremental::Rechecks,
    decided_by: Option<(String, TestSelection)>,
    /// The line that stopped the last mutant run at its first failed test.
    stopped_at: Option<String>,
    /// For each test command, the tests that passed in its baseline. A mutant run of a command
    /// stops early only on a failed-test line that names one of them.
    passed_tests: BTreeMap<String, std::sync::Arc<std::collections::BTreeSet<String>>>,
    /// The switched build of this call, when a pack of the change has a switch form.
    switched: Option<switched::Build>,
    /// The classic baseline, when the call starts the mutants without it.
    classic: Classic<'a>,
}

/// A mutant's test run: what it gave, the failed-test line that stopped it with the command
/// of the chain that printed it, and the command of the chain that ended the run.
type MutantRun = (command::Ran, Option<(String, String)>, String);

/// Runs an owed classic baseline. `Ok(None)` when the step budget cut it.
type OwedBaseline<'a> = Box<dyn FnMut() -> Result<Option<Baseline>, PackError> + 'a>;

/// The classic baseline of a call that starts its mutants without it, because the switched
/// build may decide every mutant (contract, "Mutation: the per-mutant limit and the cache").
/// It runs before the first mutant that ADLC writes into the source.
#[derive(Default)]
struct Classic<'a> {
    /// Runs the selected baseline on the unmutated tree and saves it under the key. `Ok(None)`
    /// when the step budget cut it. `None` when the baseline is not owed.
    run: Option<OwedBaseline<'a>>,
    /// The baseline that ran in the loop.
    ran: Option<Baseline>,
    /// The time that the baseline took in the loop.
    spent: Duration,
    /// The step budget cut the baseline in the loop.
    cut: bool,
    /// The refusal of the baseline in the loop, with its cause.
    error: Option<PackError>,
}
pub(crate) mod build_baseline;
pub(crate) mod carry;
pub(crate) mod coverage;
pub use coverage::{Tools as CoverageTools, tools as coverage_tools};
pub(crate) mod incremental;
pub(crate) mod kept_related;
pub(crate) mod kept_switch;
pub(crate) mod leave_out;
pub mod lint_worker;
pub(crate) mod parallel;
pub mod preview;
pub mod telemetry;

/// The `mutation.workers` setting of the repository config at the run base `base`.
pub fn workers_at_base(top: &Path, base: &str) -> Result<usize, PackError> {
    parallel::workers_at_base(top, base)
}
mod passed_baseline;
pub(crate) mod related;
pub(crate) mod saved_baselines;
pub(crate) mod scope_fallback;
pub(crate) mod style_only;
pub use scope_fallback::{ScopeCover, scope_cover};
pub(crate) mod switched;
pub mod switched_folder;
pub(crate) mod switched_workers;
pub(crate) mod syntax_covered;
pub(crate) mod test_report;
mod tool_error;
pub(crate) use tool_error::Checked;
use tool_error::LoadFailure;
pub use tool_error::MutationOutcome;
pub(crate) mod workspace;
pub use switched::verdict_reply as switch_verdict_reply;

thread_local! {
    // Standalone callers retain the checked pause; the engine scopes this to its step table.
    static VALIDATE_RUNAWAY: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Select whether a mutation call validates the saved evidence before its runaway pause.
/// Fixed tables keep their retry/continue handover; signal-driven runs validate before skipping.
pub fn with_runaway_validation<T>(enabled: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            VALIDATE_RUNAWAY.with(|value| value.set(self.0));
        }
    }
    let _restore = Restore(VALIDATE_RUNAWAY.with(|value| value.replace(enabled)));
    f()
}

/// True when a failed test command's captured output reports a test failure that proves
/// the mutant loaded, so the outcome needs no `syntaxCheck`.
pub fn reports_test_failure(output: &str) -> bool {
    test_report::reports_failed_test(output)
}

/// Whether a mutant test run reports that its tests did not load, such as pytest's collection
/// errors. Such a run proves no kill.
pub fn reports_load_failure(output: &str) -> bool {
    test_report::reports_load_failure(output)
}

#[cfg(test)]
thread_local! {
    static TEST_COMMAND_BUDGET: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    static TEST_COMMAND_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Tests start the call's budget when its first test command is about to start, so
/// setup on a loaded machine cannot spend it. `None` restores the real deadline.
#[cfg(test)]
pub(crate) fn set_budget_from_first_test_command(budget: Option<Duration>) {
    TEST_COMMAND_BUDGET.with(|hook| hook.set(budget));
    TEST_COMMAND_DEADLINE.with(|hook| hook.set(None));
}

/// When the budget set by `set_budget_from_first_test_command` started, if it has.
#[cfg(test)]
pub(crate) fn budget_from_first_test_command_started() -> Option<Instant> {
    let budget = TEST_COMMAND_BUDGET.with(std::cell::Cell::get)?;
    TEST_COMMAND_DEADLINE
        .with(std::cell::Cell::get)
        .map(|deadline| deadline - budget)
}

/// Time left before `deadline` for a test command that starts next.
pub(crate) fn time_left(deadline: Instant) -> Duration {
    #[cfg(test)]
    let deadline = match TEST_COMMAND_BUDGET.with(std::cell::Cell::get) {
        Some(budget) => TEST_COMMAND_DEADLINE
            .with(|hook| {
                let started = hook
                    .get()
                    .unwrap_or_else(|| adlc_base::clock::now() + budget);
                hook.set(Some(started));
                started
            })
            .min(deadline),
        None => deadline,
    };
    deadline.saturating_duration_since(adlc_base::clock::now())
}

fn run_tests(
    top: &Path,
    command: &str,
    timeout: Duration,
    kind: Kind,
    log: Option<PathBuf>,
) -> Result<command::Ran, PackError> {
    let limits = Limits {
        kind,
        id: if kind == Kind::Baseline {
            "baseline"
        } else {
            "mutant"
        }
        .into(),
        timeout,
        log,
        tail_bytes: 64 * 1024,
        git_config: Default::default(),
    };
    let ran = command::run_test(top, command, &limits)
        .map_err(|error| crate::setup::program(error, None, "Test command", false))?;
    if kind == Kind::Baseline {
        crate::setup::failed_output(top, &ran, &limits, "Test command", false)?;
    }
    Ok(ran)
}

/// The first non-empty line of a failed check's output, without colour codes, cut to 200 characters.
fn short_reason(tail: &str) -> String {
    let mut plain = String::new();
    let mut chars = tail.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    let line = plain.lines().map(str::trim).find(|l| !l.is_empty());
    line.map_or_else(|| "no output".to_owned(), |l| l.chars().take(200).collect())
}
fn run_syntax(
    top: &Path,
    pack: &Pack,
    label: &str,
    syntax: &str,
    files: &[String],
    limits: &Limits,
) -> Result<command::Ran, PackError> {
    crate::setup::run_planned(top, pack, label, syntax, files, false, limits)
}

impl CommandRunner<'_> {
    fn run_tests(
        &mut self,
        command: &str,
        timeout: Duration,
    ) -> Result<command::Ran, MutatorError> {
        crate::trace::without_tree(|| {
            run_tests(self.top, command, timeout, Kind::Mutant, self.log.clone())
        })
        .map_err(|error| self.capture_error(error))
    }

    /// Runs a mutant's tests, and stops at the first failed test that the owning pack's
    /// `stopAt` line reports. `may_stop` names the command whose baseline gives the tests
    /// that may stop the run. Without it, the run never stops early.
    fn run_mutant_tests(
        &mut self,
        file: &str,
        command: &str,
        timeout: Duration,
        may_stop: Option<&str>,
    ) -> Result<MutantRun, MutatorError> {
        // Only a failed-test line that names a test that passed in this command's baseline
        // stops the run. A test that prints such a line itself, or a command whose baseline
        // printed one, never stops early.
        let watch = self
            .packs
            .iter()
            .find(|pack| pack.owns(file))
            .and_then(|pack| stop_at(std::slice::from_ref(pack), command))
            .zip(may_stop.and_then(|baseline| self.passed_tests.get(baseline)))
            .map(|(stop, passed)| command::Watch::Stop(stop.clone(), passed.clone()));
        let limits = Limits {
            kind: Kind::Mutant,
            id: "mutant".into(),
            timeout,
            log: self.log.clone(),
            tail_bytes: 64 * 1024,

            git_config: Default::default(),
        };
        // A chain stops in one of its parts, and that part runs the test alone.
        crate::trace::without_tree(|| command::run_test_watched(self.top, command, &limits, watch))
            .map(|(ran, watched)| {
                // The part that ended the run: where it stopped or failed, or the last one.
                let ended = watched
                    .stopped_in
                    .clone()
                    .or(watched.failed_in)
                    .unwrap_or_else(|| command.to_owned());
                let part = watched.stopped_in.unwrap_or_else(|| command.to_owned());
                (ran, watched.stopped.map(|line| (line, part)), ended)
            })
            .map_err(|error| crate::setup::program(error, None, "Test command", false))
            .map_err(|error| self.capture_error(error))
    }

    fn capture_error(&mut self, error: PackError) -> MutatorError {
        let mutator_error = MutatorError {
            message: error.message.clone(),
            next: error.next.clone(),
        };
        if error.kind == crate::ErrorKind::Setup {
            self.setup_error = Some(error);
        }
        mutator_error
    }

    fn into_pack_error(self, error: MutatorError) -> PackError {
        // Mutator restores the file before returning. A restore error takes precedence.
        let same = |kept: &PackError| kept.message == error.message && kept.next == error.next;
        self.setup_error
            .filter(same)
            .or(self.classic.error.filter(same))
            .unwrap_or_else(|| engine_error(error))
    }
}
impl Runner for CommandRunner<'_> {
    fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
        Ok(match self.run_tests(self.command, timeout)?.exit {
            Exit::Code(0) => RunResult::Passed,
            Exit::TimedOut => RunResult::TimedOut,
            _ => RunResult::Failed,
        })
    }

    fn time_left(&mut self, deadline: Instant) -> Duration {
        time_left(deadline)
    }

    fn take_killing_file(&mut self) -> Option<adlc_mutator::TestFile> {
        self.killing_file.take()
    }

    fn take_syntax_check(&mut self) -> Option<adlc_mutator::SyntaxCheck> {
        self.syntax_check.take()
    }

    fn take_command(&mut self) -> Option<(String, TestSelection)> {
        self.decided_by.take()
    }

    fn take_stopped_at(&mut self) -> Option<String> {
        self.stopped_at.take()
    }

    fn waited(&self) -> Duration {
        command::slots::waited_total()
    }

    fn take_killing_test(&mut self) -> Option<adlc_mutator::KillingTest> {
        self.killing_test.take()
    }

    fn take_build_time(&mut self) -> Option<Duration> {
        command::phases::take()
    }

    fn take_subset(&mut self) -> Option<adlc_mutator::Subset> {
        self.rechecks.subset.take()
    }

    fn first(&self, mutant: &Mutant) -> bool {
        self.switched
            .as_ref()
            .is_some_and(|build| build.plans.contains_key(&mutant.id))
    }

    fn switches(&self, mutant: &Mutant) -> bool {
        self.switched
            .as_ref()
            .is_some_and(|build| build.files.contains(&mutant.file))
    }

    fn run_switched(
        &mut self,
        mutant: &Mutant,
        timeout: Duration,
    ) -> Result<Option<RunResult>, MutatorError> {
        self.switched_run(mutant, timeout)
    }

    fn take_path(&mut self) -> Option<(adlc_mutator::DecidedBy, Option<adlc_mutator::Reach>)> {
        self.switched.as_mut().and_then(|build| build.last.take())
    }

    fn limit(&self, default: Duration) -> Duration {
        // Only a classic baseline that ran in this loop changes the limit of the loop.
        self.classic
            .ran
            .as_ref()
            .map_or(default, |baseline| timeout(baseline.took))
    }

    fn before_classic(&mut self, _deadline: Instant) -> Result<bool, MutatorError> {
        let Some(run) = self.classic.run.as_mut() else {
            return Ok(true);
        };
        let started = adlc_base::clock::now();
        // The baseline is no part of the mutant's build time.
        let kept = command::phases::take();
        let ran = run();
        let _ = command::phases::take();
        if let Some(kept) = kept {
            command::phases::add(kept);
        }
        self.classic.spent += adlc_base::clock::since(started);
        match ran {
            Ok(Some(baseline)) => {
                self.classic.run = None;
                // From now on, every mutant gets the full limit of this baseline.
                self.rechecks.limit = timeout(baseline.took);
                if let Some(names) = &baseline.passed {
                    self.passed_tests.insert(
                        self.command.to_owned(),
                        std::sync::Arc::new(names.iter().cloned().collect()),
                    );
                }
                self.classic.ran = Some(baseline);
                Ok(true)
            }
            Ok(None) => {
                self.classic.cut = true;
                Ok(false)
            }
            Err(error) => {
                let stop = MutatorError {
                    message: error.message.clone(),
                    next: error.next.clone(),
                };
                self.classic.error = Some(error);
                Err(stop)
            }
        }
    }

    fn after_restore(&mut self, deadline: Instant) -> Result<(), MutatorError> {
        // Prove, on the unmutated tree, each test that the covering tests wanted as a killer.
        while let Some((alone, passed)) = self.rechecks.to_prove.pop_first() {
            let timeout = self.rechecks.limit.min(time_left(deadline));
            if timeout.is_zero() {
                // No time now. A later mutant asks again.
                continue;
            }
            let proof = adlc_base::clock::now();
            let ran = crate::trace::command_rerun(|| self.run_tests(&alone, timeout));
            self.rechecks.proof_time += adlc_base::clock::since(proof);
            let ran = ran?;
            let proven = ran.exit == Exit::Code(0)
                && ran
                    .tail
                    .lines()
                    .any(|out| out.strip_suffix('\r').unwrap_or(out) == passed);
            self.rechecks.proven.insert(alone, proven);
        }
        Ok(())
    }

    fn test_command(&self, file: &str) -> Option<(&str, TestSelection)> {
        Some(
            self.related
                .get(file)
                .map_or((self.command, TestSelection::Selected), |command| {
                    (command.as_str(), TestSelection::Related)
                }),
        )
    }

    fn run_mutant(
        &mut self,
        mutant: &Mutant,
        timeout: Duration,
    ) -> Result<RunResult, MutatorError> {
        self.decided_by = None;
        self.rechecks.subset = None;
        // No classic verdict before the classic baseline. The loop runs it before it writes the
        // mutant, so this only keeps the mutant pending if that order ever breaks.
        if self.classic.run.is_some() {
            return Ok(RunResult::Cut);
        }
        let command = mutant.command.as_deref().unwrap_or(self.command);
        if let Some((units, subset)) = self.rechecks.subsets.get(&mutant.id).cloned() {
            let started = adlc_base::clock::now();
            let killed = match &subset {
                Some(subset) => self.covering(&mutant.file, command, subset, timeout)?,
                None => false,
            };
            self.rechecks.subset = Some(adlc_mutator::Subset {
                units,
                command: subset.clone(),
                ms: subset
                    .as_ref()
                    .map_or(0, |_| adlc_base::clock::since(started).as_millis()),
                killed,
            });
            if let Some(subset) = subset {
                if killed {
                    self.decided_by = Some((subset, TestSelection::Covering));
                    return Ok(RunResult::Failed);
                }
                // The covering tests proved no kill. Only the full command, with its full
                // limit, decides the outcome.
                return self.full(&mutant.file, command);
            }
            return self.classify(&mutant.file, command, timeout);
        }
        let Some(recheck) = self.rechecks.by_id.get(&mutant.id).cloned() else {
            return self.checks_first(&mutant.file, command, timeout);
        };
        if let Some(killed) = self.recheck(&recheck, timeout)? {
            return Ok(killed);
        }
        // Anything but a proven kill by the killing file runs the full command with its full limit.
        self.full(&mutant.file, command)
    }
}
impl CommandRunner<'_> {
    /// Runs the run's own checks that run the same test runner before the full command
    /// (contract, "Mutation: the run's checks first"). A check kills only as the covering
    /// tests do: it stops at the failed-test line of a test that passed in the full
    /// command's baseline, that test passes alone without the mutant and fails alone with it.
    /// Without such a kill, the full command decides, with its full limit.
    fn checks_first(
        &mut self,
        file: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<RunResult, MutatorError> {
        if self.rechecks.checks_first.is_empty() {
            return self.classify(file, command, timeout);
        }
        let started = adlc_base::clock::now();
        // A wait for a heavy-check slot is no part of the limit.
        let started_waited = command::slots::waited_total();
        for check in self.rechecks.checks_first.clone() {
            let left = timeout.saturating_sub(command::slots::ran_since(started, started_waited));
            if left.is_zero() {
                break;
            }
            if self.covering(file, command, &check, left)? {
                self.decided_by = Some((check, TestSelection::Checks));
                return Ok(RunResult::Failed);
            }
        }
        self.full(file, command)
    }

    /// Runs the full command after a first phase, with `min(per-mutant limit, time left)`.
    /// A run that gets less than the limit and times out, or gets no time, is cut.
    fn full(&mut self, file: &str, command: &str) -> Result<RunResult, MutatorError> {
        let deadline = self.rechecks.deadline.unwrap_or_else(adlc_base::clock::now);
        let full = self.rechecks.limit.min(time_left(deadline));
        if full.is_zero() {
            return Ok(RunResult::Cut);
        }
        Ok(match self.classify(file, command, full)? {
            RunResult::TimedOut if full < self.rechecks.limit => RunResult::Cut,
            ran => ran,
        })
    }

    /// Runs only the units that cover the mutant's line. True only for a proven kill: the
    /// run stopped at the failed-test line of a test that passed in the full command's
    /// baseline, and that test fails again alone. A pass, a timeout, a build error and any
    /// other failure prove nothing.
    fn covering(
        &mut self,
        file: &str,
        command: &str,
        subset: &str,
        timeout: Duration,
    ) -> Result<bool, MutatorError> {
        let start = adlc_base::clock::now();
        // A wait for a heavy-check slot is no part of the limit.
        let start_waited = command::slots::waited_total();
        self.killing_file = None;
        self.syntax_check = None;
        self.stopped_at = None;
        // The units are part of the full command, so its baseline names their tests.
        let (_, stopped, _) = self.run_mutant_tests(file, subset, timeout, Some(command))?;
        // A failure without such a line, also one that reports a failed test, proves nothing
        // here. The full command decides it.
        let killed = match stopped {
            Some((line, subset)) => {
                let subset = subset.as_str();
                let Some((alone, passed)) = self.alone(file, subset, &line) else {
                    return Ok(false);
                };
                // The test must pass alone without the mutant, in this build. Without that
                // proof it could fail alone for another reason, such as a need for a test
                // that ran before it. The proof runs when the source is restored.
                match self.rechecks.proven.get(&alone) {
                    Some(true) => {
                        let left =
                            timeout.saturating_sub(command::slots::ran_since(start, start_waited));
                        let failed = self.failed_alone(file, subset, &line, left)?;
                        if failed {
                            self.stopped_at = Some(line);
                        }
                        failed
                    }
                    Some(false) => false,
                    None => {
                        self.rechecks.to_prove.insert(alone, passed);
                        false
                    }
                }
            }
            None => false,
        };
        if killed {
            self.syntax_check = Some(adlc_mutator::SyntaxCheck::not_run());
        }
        Ok(killed)
    }

    /// The test that a failed-test `line` names, by the stop line of the pack of `file`.
    fn failed_name<'l>(&self, file: &str, line: &'l str) -> Option<&'l str> {
        self.packs
            .iter()
            .find(|pack| pack.owns(file))
            .and_then(|pack| pack.mutation.stop_at.as_ref())?
            .failed_name(line)
            .filter(|name| !name.is_empty())
    }

    /// Keeps the test that the failed-test `line` names, with the command `part` that ran it,
    /// when that command can run the test alone.
    fn note_killing_test(&mut self, file: &str, part: &str, line: &str) {
        let Some(name) = self.failed_name(file, line) else {
            return;
        };
        if self.alone(file, part, line).is_some()
            && self
                .packs
                .iter()
                .find(|pack| pack.owns(file))
                .and_then(|pack| stop_at(std::slice::from_ref(pack), part))
                .is_some()
        {
            self.killing_test = Some(adlc_mutator::KillingTest {
                name: name.to_owned(),
                command: part.to_owned(),
            });
        }
    }

    /// The command that runs the test that the failed-test `line` names alone, and the line
    /// that the runner prints when that test passes.
    fn alone(&self, file: &str, command: &str, line: &str) -> Option<(String, String)> {
        let stop = self
            .packs
            .iter()
            .find(|pack| pack.owns(file))
            .and_then(|pack| pack.mutation.stop_at.as_ref())?;
        let name = stop.failed_name(line)?;
        let words = stop
            .alone
            .iter()
            .map(|word| related::literal(if word == "{test}" { name } else { word }))
            .collect::<Option<Vec<_>>>()?;
        Some((
            with_alone(command, &words.join(" ")),
            format!("{}{name}{}", stop.prefix, stop.passed),
        ))
    }

    /// Runs the test that `line` names alone against the mutant. True only when the run
    /// exits with a failure and prints that same line.
    fn failed_alone(
        &mut self,
        file: &str,
        command: &str,
        line: &str,
        timeout: Duration,
    ) -> Result<bool, MutatorError> {
        let Some((alone, _)) = self.alone(file, command, line) else {
            return Ok(false);
        };
        if timeout.is_zero() {
            return Ok(false);
        }
        let ran = crate::trace::command_rerun(|| self.run_tests(&alone, timeout))?;
        Ok(matches!(ran.exit, Exit::Code(code) if code != 0)
            && ran
                .tail
                .lines()
                .any(|out| out.strip_suffix('\r').unwrap_or(out) == line))
    }

    fn recheck(
        &mut self,
        recheck: &incremental::Recheck,
        timeout: Duration,
    ) -> Result<Option<RunResult>, MutatorError> {
        self.killing_file = None;
        self.killing_test = None;
        self.syntax_check = None;
        let ran = crate::trace::command_rerun(|| {
            self.run_tests(&recheck.command, recheck.limit.min(timeout))
        })?;
        if let Some((test, failed_line)) = &recheck.test {
            // The killing test alone fails with its own failed-test line.
            let killed = matches!(ran.exit, Exit::Code(code) if code != 0)
                && ran
                    .tail
                    .lines()
                    .any(|line| line.strip_suffix('\r').unwrap_or(line) == failed_line);
            if !killed {
                return Ok(None);
            }
            self.killing_test = Some(test.clone());
            self.stopped_at = Some(failed_line.clone());
            self.syntax_check = Some(adlc_mutator::SyntaxCheck::not_run());
            self.decided_by = Some((recheck.command.clone(), TestSelection::Recheck));
            return Ok(Some(RunResult::Failed));
        }
        let killed = matches!(ran.exit, Exit::Code(code) if code != 0)
            && test_report::only_failed_file(&ran.tail, &recheck.file);
        if !killed {
            return Ok(None);
        }
        self.killing_file = Some(recheck.file.clone());
        self.syntax_check = Some(adlc_mutator::SyntaxCheck::not_run());
        self.decided_by = Some((recheck.command.clone(), TestSelection::Recheck));
        Ok(Some(RunResult::Failed))
    }

    fn classify(
        &mut self,
        file: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<RunResult, MutatorError> {
        let start = adlc_base::clock::now();
        // A wait for a heavy-check slot is no part of the limit.
        let start_waited = command::slots::waited_total();
        self.killing_file = None;
        self.killing_test = None;
        self.syntax_check = None;
        self.stopped_at = None;
        let (mut ran, stopped, mut ended) =
            self.run_mutant_tests(file, command, timeout, Some(command))?;
        if let Some((line, part)) = stopped {
            // A test could print the line itself. The kill holds only when that test, run
            // alone with the words of the part that printed the line, fails as the runner
            // reports it.
            if self.failed_alone(
                file,
                &part,
                &line,
                timeout.saturating_sub(command::slots::ran_since(start, start_waited)),
            )? {
                self.note_killing_test(file, &part, &line);
                self.stopped_at = Some(line);
                self.syntax_check = Some(adlc_mutator::SyntaxCheck::not_run());
                return Ok(RunResult::Failed);
            }
            let left = timeout.saturating_sub(command::slots::ran_since(start, start_waited));
            if left.is_zero() {
                return Ok(RunResult::TimedOut);
            }
            (ran, _, ended) = self.run_mutant_tests(file, command, left, None)?;
        }
        // The first failed-test line of a run that did not pass names a test that a later
        // call can run alone first (contract, "Mutation: rechecking earlier kills").
        if !ran.passed() {
            let failed = ran.tail.lines().find(|line| {
                let line = line.strip_suffix('\r').unwrap_or(line);
                self.failed_name(file, line).is_some()
            });
            if let Some(line) =
                failed.map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
            {
                self.note_killing_test(file, &ended, &line);
            }
        }
        match ran.exit {
            Exit::Code(0) => return Ok(RunResult::Passed),
            Exit::TimedOut => return Ok(RunResult::TimedOut),
            Exit::Code(_) if test_report::reports_failed_test(&ran.tail) => {
                // Provenance only: the outcome does not depend on it.
                self.killing_file = test_report::killing_file(&ran.tail);
                return Ok(RunResult::Failed);
            }
            _ => {}
        }
        let pack = self
            .packs
            .iter()
            .find(|pack| pack.owns(file))
            .ok_or_else(|| MutatorError::new(format!("No pack owns mutant `{file}`.")))?;
        let syntax = pack.syntax_check.as_deref().ok_or_else(|| {
            MutatorError::new(format!(
                "Pack `{}` needs syntaxCheck to classify failed mutants.",
                pack.id
            ))
        })?;
        let left = timeout.saturating_sub(command::slots::ran_since(start, start_waited));
        if left.is_zero() {
            return Ok(RunResult::TimedOut);
        }
        // A run whose tests did not load proves no kill, even when the source compiles.
        let load_failure = test_report::reports_load_failure(&ran.tail);
        let ran = crate::trace::without_tree(|| {
            run_syntax(
                self.top,
                pack,
                &format!("Pack `{}` syntaxCheck", pack.id),
                syntax,
                &[file.into()],
                &Limits {
                    kind: Kind::Syntax,
                    id: "syntax".into(),
                    timeout: left,
                    log: self
                        .log
                        .as_ref()
                        .map(|path| path.with_file_name("syntax.log")),
                    ..Limits::default()
                },
            )
        })
        .map_err(|error| self.capture_error(error))?;
        self.syntax_check = match ran.exit {
            Exit::Code(0) => Some(adlc_mutator::SyntaxCheck::pass()),
            Exit::Code(_) => Some(adlc_mutator::SyntaxCheck::fail(short_reason(&ran.tail))),
            Exit::TimedOut => Some(adlc_mutator::SyntaxCheck::fail("timed out")),
            Exit::Signal => None,
        };
        match ran.exit {
            Exit::Code(0) if load_failure => Ok(RunResult::Unviable),
            Exit::Code(0) => Ok(RunResult::Failed),
            Exit::Code(_) => Ok(RunResult::Unviable),
            Exit::TimedOut => Ok(RunResult::TimedOut),
            Exit::Signal => Err(MutatorError::new(format!(
                "Pack `{}` syntaxCheck ended with a signal; cannot classify the mutant.",
                pack.id
            ))),
        }
    }
}
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
fn baseline(
    top: &Path,
    command: &str,
    deadline: Instant,
    packs: &[(&Pack, Vec<String>)],
) -> Result<Duration, PackError> {
    baseline_watched(
        top,
        command,
        deadline,
        crate::steps::STEP_BUDGET,
        packs,
        None,
        None,
    )
    .map(|baseline| baseline.took)
}

/// The run of a classic baseline: the run folder that keeps its failed tests, and the test
/// files that the run wrote, changed or froze.
pub(crate) struct BaselineRun<'a> {
    pub run_dir: &'a Path,
    pub folder: Option<&'a str>,
    pub tests: Vec<String>,
    /// The run id of a run step, whose build statement can hold verified base failures. The
    /// one-off mutation of `conformance mutate` has none.
    pub run: Option<&'a str>,
}

/// The failed-test line of `command`, when each command that can print it can also run one
/// test alone (contract, "Mutation: stopping at the first failed test"). A chain of selected
/// commands stops in the part that printed the line, so each part needs that form.
pub(crate) fn stop_at<'a>(packs: &'a [Pack], command: &str) -> Option<&'a manifest::StopAt> {
    let stop = stop_for(packs, command)?;
    let parts = command::chain_parts(command).unwrap_or_else(|| vec![command.to_owned()]);
    parts
        .iter()
        .all(|part| alone_fits(stop, part))
        .then_some(stop)
}

/// The failed-test line that `command` prints: the line of the first pack whose runner each
/// part of the command runs, by the words of a related form. Otherwise the line of the first
/// pack whose line has a prefix. A line without a prefix, such as `<name> FAILED`, is too
/// plain to read in the output of another runner.
pub(crate) fn stop_for<'a>(packs: &'a [Pack], command: &str) -> Option<&'a manifest::StopAt> {
    let parts = command::chain_parts(command).unwrap_or_else(|| vec![command.to_owned()]);
    packs
        .iter()
        .find(|pack| {
            pack.mutation.stop_at.is_some()
                && parts.iter().all(|part| related::runs_runner(pack, part))
        })
        .or_else(|| {
            packs.iter().find(|pack| {
                pack.mutation
                    .stop_at
                    .as_ref()
                    .is_some_and(|stop| !stop.prefix.is_empty())
            })
        })
        .and_then(|pack| pack.mutation.stop_at.as_ref())
}

/// True when the pack's `alone` words can follow `command`. A command with a `--` word passes
/// its later words to the test program, so `alone` words that start with `--` join them
/// there. Any other `alone` words cannot follow such a command.
fn alone_fits(stop: &manifest::StopAt, command: &str) -> bool {
    !command::words(command).iter().any(|word| word == "--")
        || stop.alone.first().is_some_and(|word| word == "--")
}

/// `command` with the words that run named tests alone (`words`, from the pack's `alone`).
/// When `command` already holds a `--` word, the leading `--` of `words` is left out, so the
/// test program gets every word: its name filters, then the words that select the named
/// tests. A runner whose `alone` words make each filter match only a whole test name then
/// runs the named tests, and at most a test whose whole name is an earlier filter.
pub(crate) fn with_alone(command: &str, words: &str) -> String {
    match words.strip_prefix("-- ") {
        Some(rest) if command::words(command).iter().any(|word| word == "--") => {
            format!("{command} {rest}")
        }
        _ => format!("{command} {words}"),
    }
}

/// Runs a baseline test command, as `run_tests` does. With `stop`, it also returns the names
/// of the tests that passed, when an early stop may rely on them: the run passed, printed no
/// failed-test line and named at least one test.
pub(crate) fn run_baseline_tests(
    top: &Path,
    command: &str,
    timeout: Duration,
    stop: Option<&manifest::StopAt>,
) -> Result<(command::Ran, Option<Vec<String>>), PackError> {
    let limits = Limits {
        kind: Kind::Baseline,
        id: "baseline".into(),
        timeout,
        log: None,
        tail_bytes: 64 * 1024,

        git_config: Default::default(),
    };
    let (ran, watched) = command::run_test_watched(
        top,
        command,
        &limits,
        stop.map(|stop| command::Watch::Collect(stop.clone())),
    )
    .map_err(|error| crate::setup::program(error, None, "Test command", false))?;
    crate::setup::failed_output(top, &ran, &limits, "Test command", false)?;
    let names = (stop.is_some() && ran.passed() && !watched.failed && !watched.passed.is_empty())
        .then(|| watched.passed.into_iter().collect());
    Ok((ran, names))
}

/// The passed tests of each command's baseline: the selected command's, and those of each
/// related baseline that passed under `key`.
fn passed_tests(
    selected: &str,
    passed: Option<&[String]>,
    key: &str,
    related: &serde_json::Map<String, Value>,
) -> BTreeMap<String, std::sync::Arc<std::collections::BTreeSet<String>>> {
    let set = |names: &[String]| std::sync::Arc::new(names.iter().cloned().collect());
    let mut all = BTreeMap::new();
    if let Some(names) = passed {
        all.insert(selected.to_owned(), set(names));
    }
    for (command, record) in related {
        if related::passed(record, key, command)
            && let Ok(names) = serde_json::from_value::<Vec<String>>(record["passedTests"].clone())
        {
            all.insert(command.clone(), set(&names));
        }
    }
    all
}

/// The selected baseline of one call: its test command on the unmutated tree.
pub(crate) struct Baseline {
    /// The time of the test command.
    took: Duration,
    /// The names of the passed tests that `run_baseline_tests` keeps.
    passed: Option<Vec<String>>,
}

/// As `baseline`, and the names of the passed tests that `run_baseline_tests` keeps.
fn baseline_watched(
    top: &Path,
    command: &str,
    deadline: Instant,
    budget: Duration,
    packs: &[(&Pack, Vec<String>)],
    stop: Option<&manifest::StopAt>,
    run: Option<&BaselineRun<'_>>,
) -> Result<Baseline, PackError> {
    baseline_syntax(top, deadline, packs)?;
    let budget_cut = || {
        PackError::new(
            "The mutation step budget ran out before the baseline could finish.",
            format!(
                "The test command may hang. A fresh mutation step has a budget of {} seconds. Check the new test files for hangs; fix or remove those files. If it still hangs with no new tests, restore the implementation from build. Call done to continue once the command can finish within the budget.",
                budget.as_secs()
            ),
        ).with_cause("budget-exhausted")
    };
    let left = time_left(deadline);
    if left.is_zero() {
        return Err(budget_cut());
    }
    let (ran, names) = run_baseline_tests(top, command, left, stop)?;
    match ran.exit {
        Exit::Code(0) => {}
        Exit::TimedOut => {
            if let Some(run) = run
                && let Some(folder) = run.folder
                && let Ok(before) = changes::snapshot(top, run.run_dir)
            {
                crate::test_overlap::record_timeout_at(
                    top,
                    run.run_dir,
                    folder,
                    "mutation",
                    command,
                    "baseline",
                    u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
                    &before,
                    budget,
                    left,
                );
            }
            return Err(budget_cut());
        }
        _ => {
            // A baseline that fails only in the verified base failures of the build of the
            // same tree leaves mutation incomplete (contract §6, "Mutation: a baseline that
            // fails on the run base"). No mutant runs on a red baseline.
            if let Some(run) = run
                && let Some(ticket) = run.run
            {
                if let Some(record) =
                    crate::base_failures::mutation_incomplete(top, ticket, command, &ran)
                {
                    crate::base_failures::save_mutation(run.run_dir, &record)?;
                    crate::trace::cause(crate::base_failures::MUTATION_CAUSE);
                    let tests = crate::base_failures::test_lines(&record, 10).join(", ");
                    return Err(PackError::new(
                        format!(
                            "The test command `{command}` fails without mutants, only in tests that fail the same way on the run base: {tests}. Mutation cannot tell which mutants the tests kill, so it is incomplete."
                        ),
                        "Do not change code or those tests for this. The run records mutation as incomplete and goes on.",
                    )
                    .with_cause(crate::base_failures::MUTATION_CAUSE));
                }
                if let Some(record) =
                    crate::base_failures::mutation_incomplete_known(top, ticket, command, &ran)
                {
                    crate::base_failures::save_known_mutation(run.run_dir, &record)?;
                    crate::trace::cause(crate::base_failures::MUTATION_CAUSE);
                    let tests = record
                        .commands
                        .iter()
                        .flat_map(|command| command.failures.iter())
                        .take(10)
                        .map(|failure| format!("`{}` in `{}`", failure.name, failure.target))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(PackError::new(
                        format!(
                            "The test command `{command}` fails without mutants, only in tests that are known base failures: {tests}. Mutation cannot tell which mutants the tests kill, so it is incomplete."
                        ),
                        "Do not change code or those tests for this. The run records mutation as incomplete and goes on.",
                    )
                    .with_cause(crate::base_failures::MUTATION_CAUSE));
                }
            }
            let mut message = "The test command fails without mutants.".to_owned();
            // Only named failed tests can point at the new test files.
            let names = crate::failed_tests::names_of(command, &ran.tail);
            // The implementation is the one that build checked, so a failure only in tests
            // that the run did not write, change or freeze is outside the change.
            let outside = run.is_some_and(|run| {
                let own = crate::setup::RunTests::read(top, &run.tests);
                !names.is_empty() && !names.iter().any(|name| own.named_in(name))
            });
            let mut next = if outside {
                "Read the failed tests below. None of them is a test that this run wrote, changed or froze, so the failure is outside the change. Do not change those tests or the implementation. Such a failure can be flaky, such as a timeout on a busy machine, so call done once more. If the same tests fail again, ask the owner how to go on."
            } else if !names.is_empty() {
                "Read the failed tests below. If a new test file fails, fix it, then call done. If all failed tests are tests that this run did not write, restore the implementation from build. Then retry."
            } else {
                "The output names no failed test. Thus the cause is not known. Read the end of the output in `failed-tests.json` in the run folder and in the baseline log. Fix what it shows, then call done."
            }
            .to_owned();
            // The failed tests and the end of the output stay in the run folder, and the
            // refusal names them (contract §6, "The failed tests of a step").
            if let Some(run_dir) = run.map(|run| run.run_dir) {
                let exit = match ran.exit {
                    Exit::Code(code) => format!("exit code {code}"),
                    Exit::Signal => "a signal".into(),
                    Exit::TimedOut => "a timeout".into(),
                };
                let failed = [crate::failed_tests::Failed::of(command, &exit, &ran.tail)];
                let tree = adlc_evidence::subject(top, "HEAD", None)
                    .ok()
                    .map(|subject| subject.git_tree);
                crate::failed_tests::save(run_dir, "mutation", tree.as_deref(), &failed);
                message.push('\n');
                message.push_str(&crate::failed_tests::refusal_text(run_dir, &failed));
                if crate::test_failure::before_change(run_dir).is_some_and(|before| {
                    failed[0]
                        .tests
                        .iter()
                        .any(|name| before.names().contains(name))
                }) {
                    next.push_str(crate::failed_tests::BASE_FAILURE_NEXT);
                }
            }
            return Err(PackError::new(message, next).with_cause("baseline-failed"));
        }
    }
    Ok(Baseline {
        // The command's own time, without a wait for a heavy-check slot.
        took: ran.took,
        passed: names,
    })
}
/// The files whose tests are the run's own: each changed file of the snapshot `before`,
/// which holds the inline tests of changed code, and each test that the run froze.
fn run_files(watched: &test_record::Frozen, before: &Value) -> Vec<String> {
    let mut files = before["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["path"].as_str().map(str::to_owned))
        .chain(watched.files.iter().map(|file| file.path.clone()))
        .collect::<Vec<_>>();
    files.sort();
    files.dedup();
    files
}

/// Refuses to start the classic baseline when it timed out on this tree earlier in this run,
/// or when its recorded time does not fit the time left.
fn guard_classic(ctx: &Ctx, command: &str) -> Result<(), PackError> {
    let settled = crate::test_overlap::settle(ctx, "mutation", &[command.to_owned()]);
    let remaining = time_left(ctx.deadline);
    if let Some(error) =
        crate::test_command_guard::before_command(ctx, &settled, command, remaining)
    {
        return Err(error);
    }
    Ok(())
}

/// Runs the selected baseline of the run path on the unmutated tree and checks that it
/// changed no file. Its time is in whole milliseconds, the value that later calls read.
fn run_classic(
    ctx: &Ctx,
    command: &str,
    packs: &[Pack],
    watched: &test_record::Frozen,
    before: &Value,
) -> Result<Baseline, PackError> {
    let mut baseline = baseline_watched(
        ctx.top,
        command,
        ctx.deadline,
        crate::steps::step_budget(ctx.top, ctx.run_dir),
        &[],
        stop_at(packs, command),
        Some(&BaselineRun {
            run_dir: ctx.run_dir,
            folder: Some(ctx.folder),
            tests: run_files(watched, before),
            run: Some(ctx.run),
        }),
    )?;
    baseline.took =
        Duration::from_millis(u64::try_from(baseline.took.as_millis()).unwrap_or(u64::MAX));
    watched.unchanged(ctx.top, "the baseline test command")?;
    if changes::snapshot(ctx.top, ctx.run_dir)? != *before {
        return Err(error(
            "The baseline test command changed files. Restore them and stop the command from editing files.",
        ).with_cause("code-changed"));
    }
    Ok(baseline)
}

/// True when the switched build can decide every mutant without the classic baseline: each
/// mutant is pending with a plan in a ready build, was decided on that build under this key,
/// or is `invalid`. A carried mutant, or any other outcome, needs the classic baseline of the
/// key.
fn switched_decides_all(build: Option<&switched::Build>, mutants: &[Mutant]) -> bool {
    let Some(build) = build else {
        return false;
    };
    mutants.iter().all(|mutant| {
        if mutant.outcome == "pending" {
            build.plans.contains_key(&mutant.id)
        } else if mutant.outcome == "invalid" && mutant.path.is_none() {
            // A mutant that does not apply never runs, so it needs no baseline.
            true
        } else {
            !mutant.carried
                && matches!(
                    mutant.path,
                    Some(adlc_mutator::DecidedBy::Switch | adlc_mutator::DecidedBy::SwitchWhole)
                )
        }
    })
}

/// The refusal of a call that finished no mutant because the step budget cut the classic
/// baseline that a mutant needed. A call that finished mutants reports progress instead.
fn lazy_cut(result: &Value, completed_before: usize, budget: Duration) -> Result<(), PackError> {
    let mutants = result["mutants"].as_array().into_iter().flatten();
    let finished = mutants
        .clone()
        .filter(|m| m["outcome"] != "pending")
        .count();
    if finished > completed_before {
        return Ok(());
    }
    let pending = mutants.filter(|m| m["outcome"] == "pending").count();
    crate::trace::cause("mutants-pending");
    Err(PackError::new(
        format!(
            "The step budget ran out in the classic baseline, which a mutant that the switched build cannot decide needs; no mutant finished in this call.{}",
            estimate(result, pending, budget)
        ),
        "Call done to continue. The next call runs the classic baseline before the mutants.",
    ))
}

fn baseline_syntax(
    top: &Path,
    deadline: Instant,
    packs: &[(&Pack, Vec<String>)],
) -> Result<(), PackError> {
    for (pack, files) in packs {
        let syntax = pack.syntax_check.as_deref().ok_or_else(|| {
            error(format!(
                "Pack `{}` needs syntaxCheck before mutation.",
                pack.id
            ))
        })?;
        let left = deadline.saturating_duration_since(adlc_base::clock::now());
        if left.is_zero() {
            return Err(PackError::new(
                "The mutation step budget ran out before the baseline syntaxCheck could finish.",
                "Make the pack's syntaxCheck finish within the step budget, then call done to continue.",
            )
            .with_cause("budget-exhausted"));
        }
        let label = format!("Pack `{}` baseline syntaxCheck", pack.id);
        let limits = Limits {
            kind: Kind::Syntax,
            id: "syntax".into(),
            timeout: left,
            tail_bytes: 64 * 1024,
            ..Limits::default()
        };
        let ran =
            crate::trace::without_tree(|| run_syntax(top, pack, &label, syntax, files, &limits))?;
        crate::setup::failed_output(top, &ran, &limits, &label, false)?;
        if !ran.passed() {
            return Err(PackError::new(
                format!(
                    "Pack `{}` baseline syntaxCheck failed ({:?}).\n{}",
                    pack.id, ran.exit, ran.tail
                ),
                "Fix the unmutated source or install the pack's syntaxCheck tools, then call done again.",
            ).with_cause("baseline-failed"));
        }
    }
    Ok(())
}

fn timeout(baseline: Duration) -> Duration {
    Duration::from_secs(60).max(baseline.saturating_mul(5))
}
fn test_pack<'a>(packs: &'a [Pack], file: &str) -> Option<&'a Pack> {
    // Some tests (for example `.test.jsx`) are recognized by a pack without
    // being source that any pack can mutate. An owner always takes precedence.
    if let Some(owner) = packs.iter().find(|pack| pack.owns(file)) {
        return owner.is_test(file).then_some(owner);
    }
    packs.iter().find(|pack| pack.is_test(file))
}

fn is_test(packs: &[Pack], file: &str) -> bool {
    test_pack(packs, file).is_some()
}

/// The signal rules of the run base's config, for the paths that are no production code
/// (contract §5, "Paths that change no behavior"). When the config cannot be read, no file is a
/// story, so story files are mutated as code.
fn non_production_rules(
    top: &Path,
    base: &str,
    verification: &[String],
) -> adlc_signals::RepoRules {
    let mut rules = crate::team_rules::base_text(top, base, ".adlc/config.json")
        .ok()
        .and_then(|text| adlc_signals::RepoRules::from_config_json(text.as_deref()).ok())
        .unwrap_or_default();
    rules.verification.push(verification.to_vec());
    rules
}

/// Whether the changed file `file` is code that mutation mutates: a pack owns it, and it is
/// no test, no generated file in `marked` and no non-production path of `support`.
fn mutated(
    packs: &[Pack],
    marked: &BTreeSet<String>,
    support: &adlc_signals::RepoRules,
    file: &str,
) -> bool {
    !is_test(packs, file)
        && !marked.contains(file)
        && !adlc_signals::non_production(file, support)
        && packs.iter().any(|pack| pack.owns(file))
}

/// The changed lines of each file of `paths` that mutation mutates. With a line base in
/// the run folder, they are only the lines that also differ from it.
fn lines_to_mutate<'a>(
    ctx: &Ctx,
    packs: &[Pack],
    changed: &mut changes::ChangeSnapshot,
    paths: &'a [String],
    marked: &BTreeSet<String>,
    support: &adlc_signals::RepoRules,
    ci_only: &[String],
) -> Result<BTreeMap<&'a String, Option<BTreeSet<usize>>>, PackError> {
    let lines = paths
        .iter()
        .filter(|file| mutated(packs, marked, support, file))
        .filter(|file| !ci_only.iter().any(|path| path == *file))
        .map(|file| Ok((file, changed.changed_lines(file)?)))
        .collect::<Result<BTreeMap<_, _>, PackError>>()?;
    only_since_line_base(ctx, lines)
}

fn skipped_test(file: &str) -> Value {
    json!({"file":file,"reason":"test file"})
}
fn owned_input(
    top: &Path,
    pack: &Pack,
    file: &str,
    lines: Option<std::collections::BTreeSet<usize>>,
) -> Result<Option<Input>, PackError> {
    if file.starts_with(".adlc/")
        || !pack.owns(file)
        || pack.is_test(file)
        || !top.join(file).is_file()
    {
        return Ok(None);
    }
    let bytes = fs::read(safe_file(top, file)?).map_err(|e| error(e.to_string()))?;
    let lines = without_test_modules(file, &bytes, lines);
    Ok(Some(Input {
        file: file.into(),
        bytes,
        lines,
    }))
}
/// Leave out the 1-based lines of inline test modules: they are tests, not code to mutate.
fn without_test_modules(
    file: &str,
    bytes: &[u8],
    lines: Option<std::collections::BTreeSet<usize>>,
) -> Option<std::collections::BTreeSet<usize>> {
    let Some(crate::test_modules::Modules::Parsed { spans, .. }) =
        crate::test_modules::find(file, bytes)
    else {
        return lines;
    };
    if spans.is_empty() {
        return lines;
    }
    let line_of = |offset: usize| 1 + bytes[..offset].iter().filter(|b| **b == b'\n').count();
    let tests: std::collections::BTreeSet<usize> = spans
        .iter()
        .flat_map(|span| line_of(span.start)..=line_of(span.end))
        .collect();
    let all = lines.unwrap_or_else(|| (1..=line_of(bytes.len())).collect());
    Some(all.difference(&tests).copied().collect())
}
fn reply(input: &Value, work: impl FnOnce() -> Result<Value, PackError>) -> Value {
    match work() {
        Ok(mut answer) => {
            answer["id"] = input["id"].clone();
            answer
        }
        Err(e) => json!({"id":input["id"],"error":e.message,"next":e.next}),
    }
}
fn field<'a>(input: &'a Value, name: &str) -> Result<&'a str, PackError> {
    input[name]
        .as_str()
        .ok_or_else(|| error(format!("Send `{name}` as a string.")))
}
pub fn substitute_reply(input: &Value) -> Value {
    reply(input, || {
        let text = field(input, "text")?;
        let spec = serde_json::from_value(input["substitute"].clone())
            .map_err(|e| error(e.to_string()))?;
        Ok(json!({"mutants":adlc_mutator::substitute::apply(text,&spec).map_err(engine_error)?}))
    })
}
pub fn run_tests_reply(input: &Value) -> Value {
    reply(input, || {
        let top = Path::new(field(input, "repo")?);
        let command = field(input, "testCommand")?;
        let ran = command::run_test(top, command, &Limits::default())?;
        Ok(json!({"passed":ran.passed()}))
    })
}
pub fn mutate_reply(input: &Value) -> Value {
    reply(input, || {
        let top = Path::new(field(input, "repo")?);
        let id = field(input, "pack")?;
        let command = field(input, "testCommand")?;
        let changed = input["changed"]
            .as_array()
            .ok_or_else(|| error("Send changed as a list of files and lines."))?;
        let all_packs = manifest::builtin()?;
        let pack = all_packs
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| error(format!("Unknown built-in pack `{id}`.")))?;
        // The copy of a switched build lists the checkout with the vetted git, which refuses a
        // working directory outside a clone. Refuse at once, before any baseline runs.
        if input["switched"] == true {
            adlc_evidence::git_read_command(top).map_err(|e| {
                PackError::new(
                    format!("The switched build cannot copy the source: {}", e.message),
                    e.next,
                )
            })?;
        }
        let state = top.join(".adlc/mutation-conformance");
        adlc_mutator::recover(top, &state).map_err(engine_error)?;
        let started = adlc_base::clock::now();
        let deadline = started + crate::steps::STEP_BUDGET;
        let mut stages = StageTimes::default();
        let mut inputs = Vec::new();
        let mut skipped = Vec::new();
        for entry in changed {
            let file = field(entry, "file")?;
            let lines = if entry["lines"].is_null() {
                None
            } else {
                Some(
                    entry["lines"]
                        .as_array()
                        .ok_or_else(|| error("lines must be a list or null."))?
                        .iter()
                        .map(|v| {
                            v.as_u64()
                                .filter(|n| *n > 0)
                                .map(|n| n as usize)
                                .ok_or_else(|| error("Line numbers must be positive integers."))
                        })
                        .collect::<Result<_, _>>()?,
                )
            };
            if pack.is_test(file) && is_test(all_packs, file) {
                skipped.push(skipped_test(file));
            } else if let Some(input) = owned_input(top, pack, file, lines)? {
                inputs.push(input);
            }
        }
        // The pack's selection applies or, in shadow mode, only marks (contract, "Mutation: mutant
        // selection").
        let mut engine = builtin(id)?;
        let mut generated = style_only::generate(pack, &mut engine, inputs)?;
        generated.skipped.extend(skipped);
        let files = generated
            .mutants
            .iter()
            .map(|m| m.file.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let syntax_packs = if files.is_empty() {
            Vec::new()
        } else {
            vec![(pack, files)]
        };
        let packs = std::slice::from_ref(pack);
        // The one-off reply reuses its saved passing baselines only when the caller asks for
        // it and every input of them is the same (contract, "Mutation: saved baselines").
        let reuse = input["reuseBaselines"] == true;
        let inputs = reuse
            .then(|| saved_baselines::inputs(top, pack, command, &input["changed"]))
            .flatten();
        let saved_state = if inputs.is_some() {
            Some(one_off_switched(top)?)
        } else {
            None
        };
        let saved = saved_state
            .as_deref()
            .zip(inputs.as_deref())
            .map(|(state, inputs)| saved_baselines::load(state, inputs, command))
            .unwrap_or_default();
        // The syntax check runs before any baseline, unless it passed under the same inputs.
        let syntax_passed = !syntax_packs.is_empty();
        if saved.syntax && syntax_passed {
            stages.syntax_reused = true;
        } else {
            let syntax_started = adlc_base::clock::now();
            baseline_syntax(top, deadline, &syntax_packs)?;
            stages.syntax = adlc_base::clock::since(syntax_started);
        }
        // The selected baseline: saved, run now, or owed until a classic verdict needs it. It
        // waits only for a switched build that no coverage measurement comes before.
        let defer = input["switched"] == true && input["coverage"] != true;
        // With a run folder, a failed selected baseline keeps its failed tests there, and the
        // changed files hold the run's own tests (contract §6, "The failed tests of a step").
        let run = match &input["runDir"] {
            Value::Null => None,
            Value::String(dir) => Some(BaselineRun {
                run_dir: Path::new(dir),
                folder: input["folder"].as_str(),
                tests: changed
                    .iter()
                    .filter_map(|entry| entry["file"].as_str().map(str::to_owned))
                    .collect(),
                run: None,
            }),
            _ => {
                return Err(error(
                    "Send runDir as the path of the run folder, or leave it out.",
                ));
            }
        };
        let selected_baseline = || -> Result<Baseline, PackError> {
            let mut baseline = baseline_watched(
                top,
                command,
                deadline,
                crate::steps::STEP_BUDGET,
                &[],
                stop_at(packs, command),
                run.as_ref(),
            )?;
            // A reused baseline gives the same limit as the run that it saved.
            baseline.took =
                Duration::from_millis(u64::try_from(baseline.took.as_millis()).unwrap_or(u64::MAX));
            Ok(baseline)
        };
        let mut classic = match saved.selected {
            Some((took, passed)) => {
                stages.baseline_reused = true;
                Some(Baseline { took, passed })
            }
            None if defer => None,
            None => {
                let started = adlc_base::clock::now();
                let baseline = selected_baseline()?;
                stages.baseline = adlc_base::clock::since(started);
                stages.baseline_ran = true;
                Some(baseline)
            }
        };
        stages.related_reused = saved.related.len();
        let mut related_baselines = saved.related;
        let related_started = adlc_base::clock::now();
        // The one-off reply has no run base, so it cannot prove a package script unchanged.
        let (prepared, _) = related::prepare_plans(
            top,
            None,
            packs,
            command,
            &generated.mutants,
            deadline,
            related::Baselines {
                // Without saved baselines, the one-off reply never reads its records again.
                key: inputs.as_deref().unwrap_or(""),
                records: &mut related_baselines,
            },
            || Ok(()),
        )?;
        stages.related = adlc_base::clock::since(related_started);
        // Only baselines that left the tree as it was are saved.
        let save_baselines = |classic: Option<&Baseline>| {
            if let (Some(state), Some(inputs)) = (&saved_state, &inputs)
                && saved_baselines::inputs(top, pack, command, &input["changed"]).as_ref()
                    == Some(inputs)
            {
                // A reply whose baselines cannot be saved goes on. A later reply runs them again.
                let _ = saved_baselines::save(
                    state,
                    inputs,
                    command,
                    classic.map(|baseline| (baseline.took, baseline.passed.as_deref())),
                    &related_baselines,
                    syntax_passed,
                );
            }
        };
        save_baselines(classic.as_ref());
        let mut coverage = serde_json::Map::new();
        let coverage_started = adlc_base::clock::now();
        // The one-off reply measures coverage only when the caller asks for it.
        if input["coverage"] == true {
            coverage::measure(
                &coverage::Measure {
                    top,
                    dir: &state.join("coverage"),
                    key: "",
                    deadline,
                    selected: command,
                    // The caller asked for it, whatever the estimate.
                    baselines: BTreeMap::new(),
                    min_estimate: Duration::ZERO,
                },
                &prepared,
                &generated.mutants,
                &mut coverage,
                || Ok(()),
            )?;
        }
        stages.coverage = adlc_base::clock::since(coverage_started);
        let cleanup = adlc_base::clock::now();
        let _ = fs::remove_dir_all(state.join("coverage"));
        stages.cleanup += adlc_base::clock::since(cleanup);
        let subsets = coverage::subsets(&prepared, command, &generated.mutants, "", &coverage);
        // The one-off reply builds the switched build only when the caller asks for it.
        // When the caller does not say, it uses a saved ready build, and only when every
        // input of it is the same. `false` turns it off (contract, "Mutation: switched build").
        let mut switched_record = Value::Null;
        let mut build = None;
        let reuse_only = input["switched"].is_null();
        // The folder lies beside the repository, so the reply leaves no file in it. It
        // stays after the reply: a later reply reuses its stages only when every input
        // of them is the same.
        let folder = if input["switched"] == true {
            Some(one_off_switched(top)?)
        } else {
            saved_switched(top, &input["switched"])
        };
        let (switched_dir, _switched_lease) = match &folder {
            Some(folder) if switched::has_switch(&prepared, &generated.mutants) => {
                switched::copy_dir(top, folder)
            }
            Some(folder) => (folder.join("switched"), None),
            None => (PathBuf::new(), None),
        };
        if let Some(folder) = folder {
            let kept = _switched_lease.is_some();
            let kept_fresh = _switched_lease.as_ref().is_some_and(|lease| lease.fresh);
            let mut engine = builtin(id)?;
            let switched_started = adlc_base::clock::now();
            switched_record = switched::load_record(&folder, "one-off");
            let prepared_stages = switched::prepare(
                &switched::Prepare {
                    top,
                    state: &folder,
                    dir: &switched_dir,
                    kept,
                    kept_fresh,
                    key: "one-off",
                    deadline,
                    selected: command,
                    packs,
                    reuse_only,
                    // The caller asked for the build, so its stages have no limit of their own.
                    cap: None,
                },
                &prepared,
                &generated.mutants,
                &mut switched_record,
                &mut |file, source, mutants, vars| {
                    engine
                        .switched(file, source, mutants, vars)
                        .map_err(engine_error)
                },
            )?;
            stages.switched = adlc_base::clock::since(switched_started);
            if prepared_stages == switched::Stages::Done {
                build = switched::Build::new(
                    &switched_dir,
                    &prepared,
                    command,
                    &generated.mutants,
                    "one-off",
                    &switched_record,
                );
            }
        }
        // The owed baseline runs now unless the switched build can decide every mutant.
        if classic.is_none() && !switched_decides_all(build.as_ref(), &generated.mutants) {
            let started = adlc_base::clock::now();
            let baseline = selected_baseline()?;
            stages.baseline = adlc_base::clock::since(started);
            stages.baseline_ran = true;
            save_baselines(Some(&baseline));
            classic = Some(baseline);
        }
        // Until the classic baseline runs, only the switched build decides, with a limit from
        // its baseline on the copy.
        let limit = match &classic {
            Some(baseline) => timeout(baseline.took),
            None => timeout(Duration::from_millis(
                switched::baseline_ms(&switched_record).unwrap_or(0),
            )),
        };
        // The one-off reply runs the workers of the switched build only when the caller
        // asks for them, with a count or `auto`.
        let mut by_workers = 0;
        if let Some(build) = &build {
            let workers = match &input["workers"] {
                Value::Null => 1,
                value => config::mutation_workers_from(
                    &json!({"mutation":{"workers":value}}).to_string(),
                )?,
            };
            if workers > 1 {
                let workers_started = adlc_base::clock::now();
                let state = one_off_switched(top)?;
                by_workers = switched_workers::run(
                    &switched_workers::Batch {
                        top,
                        state: &state,
                        logs: &state.join("logs"),
                        command,
                        related: &prepared.related,
                        packs,
                        deadline,
                        timeout: limit,
                        workers,
                        cores: config::cores(),
                    },
                    build,
                    &mut generated.mutants,
                )?;
                stages.workers = adlc_base::clock::since(workers_started);
            }
        }
        let owed = classic.is_none().then(|| {
            let save_baselines = &save_baselines;
            let selected_baseline = &selected_baseline;
            Box::new(move || match selected_baseline() {
                Err(cut) if cut.cause == Some("budget-exhausted") => Ok(None),
                Err(error) => Err(error),
                Ok(baseline) => {
                    // The loop calls this while the source holds its original bytes.
                    save_baselines(Some(&baseline));
                    Ok(Some(baseline))
                }
            }) as OwedBaseline<'_>
        });
        let switch_files = prepared.switch.keys().cloned().collect::<BTreeSet<_>>();
        let no_switch_files = prepared.no_switch_files.clone();
        let mut runner = CommandRunner {
            top,
            command,
            switched: build,
            passed_tests: passed_tests(
                command,
                classic
                    .as_ref()
                    .and_then(|baseline| baseline.passed.as_deref()),
                inputs.as_deref().unwrap_or(""),
                &related_baselines,
            ),
            related: prepared.related,
            packs,
            log: None,
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: incremental::Rechecks {
                limit,
                deadline: Some(deadline),
                subsets,
                ..Default::default()
            },
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic {
                run: owed,
                ..Classic::default()
            },
        };
        let mutants_started = adlc_base::clock::now();
        let ran = adlc_mutator::run(
            top,
            &state,
            &mut generated.mutants,
            deadline,
            limit,
            &mut runner,
        );
        // A baseline that the loop ran is a stage of its own.
        stages.mutants =
            adlc_base::clock::since(mutants_started).saturating_sub(runner.classic.spent);
        if runner.classic.ran.is_some() || runner.classic.cut {
            stages.baseline = runner.classic.spent;
            stages.baseline_ran = true;
        }
        stages.recheck = runner.rechecks.proof_time;
        let cut = runner.classic.cut;
        ran.map_err(|error| runner.into_pack_error(error))?;
        // A cut selected baseline ends the reply, wherever it runs.
        if cut {
            return Err(PackError::new(
                "The mutation step budget ran out before the baseline could finish.",
                "Make the test command finish within the step budget, then send the request again.",
            )
            .with_cause("budget-exhausted"));
        }
        stages.total = adlc_base::clock::since(started);
        assign_classic_reasons(
            &mut generated.mutants,
            &switch_files,
            &no_switch_files,
            &switched_record,
        );
        let mutants = serde_json::to_value(&generated.mutants).map_err(|e| error(e.to_string()))?;
        let classic_reasons =
            classic_reason_counts(mutants.as_array().map(Vec::as_slice).unwrap_or_default());
        Ok(
            json!({"mutants":mutants,"classicReasons":classic_reasons,"skipped":generated.skipped,"unmatched":generated.unmatched,"relatedBaselines":related_baselines,"coverage":coverage,"switched":switched_record,"byWorkers":by_workers,"stages":stages.to_json()}),
        )
    })
}

/// The wall time of each stage of a one-off reply.
#[derive(Debug, Default)]
struct StageTimes {
    /// The baseline syntax check on the unmutated tree. Zero when the reply reused it.
    syntax: Duration,
    /// Whether the reply reused a saved passing baseline syntax check instead of running it.
    syntax_reused: bool,
    /// The selected test command on the unmutated tree. Zero when the reply reused it.
    baseline: Duration,
    /// Whether the reply reused the saved selected baseline instead of running it.
    baseline_reused: bool,
    /// Whether the reply ran the selected baseline. A reply whose switched build decided
    /// every mutant neither runs nor reuses it.
    baseline_ran: bool,
    /// The number of saved related baselines that the reply reused.
    related_reused: usize,
    /// The related plans, with their listings, same-build checks and related baselines.
    related: Duration,
    /// The coverage measurement.
    coverage: Duration,
    /// The stages of the switched build.
    switched: Duration,
    /// The workers of the switched build, before the mutant loop.
    workers: Duration,
    /// The mutant loop, with the recheck proofs, without a selected baseline that it ran.
    mutants: Duration,
    /// The recheck proofs on the restored tree. They are a part of the `ms` of each mutant.
    recheck: Duration,
    /// The removal of the coverage and switched build folders.
    cleanup: Duration,
    /// The whole reply after the mutants were generated.
    total: Duration,
}

impl StageTimes {
    fn to_json(&self) -> Value {
        let ms = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        json!({
            "syntaxMs": ms(self.syntax),
            "syntaxReused": self.syntax_reused,
            "baselineMs": ms(self.baseline),
            "baselineReused": self.baseline_reused,
            "baselineRan": self.baseline_ran,
            "relatedReused": self.related_reused,
            "relatedMs": ms(self.related),
            "coverageMs": ms(self.coverage),
            "switchedMs": ms(self.switched),
            "workersMs": ms(self.workers),
            "mutantsMs": ms(self.mutants),
            "recheckMs": ms(self.recheck),
            "cleanupMs": ms(self.cleanup),
            "totalMs": ms(self.total),
        })
    }
}

/// The folder of a saved switched build that a one-off reply may use without asking for a
/// build: only when the request does not name `switched` and the folder holds a saved record.
/// A folder that cannot be worked out, such as for a repository at the root of the file
/// system, holds no saved build.
fn saved_switched(top: &Path, switched: &Value) -> Option<PathBuf> {
    if !switched.is_null() {
        return None;
    }
    let folder = one_off_switched(top).ok()?;
    switched::load_record(&folder, "one-off")
        .is_object()
        .then_some(folder)
}

/// The state folder of the switched build of a one-off reply: a folder beside the repository.
fn one_off_switched(top: &Path) -> Result<PathBuf, PackError> {
    let top = top.canonicalize().map_err(|e| error(e.to_string()))?;
    let mut name = top
        .file_name()
        .ok_or_else(|| error("The repository folder needs a name."))?
        .to_os_string();
    name.push(".adlc-switched");
    Ok(top.with_file_name(name))
}

fn without_notes(ctx: &Ctx, mut snapshot: Value) -> Value {
    let notes = format!(".adlc/changes/{}/mutation.json", ctx.folder);
    snapshot["files"]
        .as_array_mut()
        .expect("snapshot files")
        .retain(|v| v["path"] != notes);
    snapshot
}
fn notes_path(ctx: &Ctx) -> PathBuf {
    ctx.top
        .join(format!(".adlc/changes/{}/mutation.json", ctx.folder))
}
const NOTES_EXAMPLE: &str = r#"{"schema":"adlc.mutation-notes/1","explanations":[{"mutant":"<survivor id>","reason":"<why no test can kill it>"}]}"#;

fn explanations(ctx: &Ctx) -> Result<Vec<(String, String)>, PackError> {
    let invalid = |message: String| {
        PackError::new(
            message,
            format!(
                "Fix .adlc/changes/{}/mutation.json to {NOTES_EXAMPLE} with {{mutant, reason}} entries.",
                ctx.folder
            ),
        )
    };
    // After a finish, the explanations of earlier rounds live in the run record (contract
    // §7.2, "Folded run files"). A later round keeps them, and a new mutation.json adds to them.
    let folded = notes_path(ctx)
        .parent()
        .and_then(|dir| adlc_evidence::run_data::folded(dir, "mutation.json"))
        .or_else(|| fs::read(ctx.run_dir.join("run-files").join("mutation.json")).ok())
        .map(|text| notes(&text, &invalid))
        .transpose()?
        .unwrap_or_default();
    let text = match fs::read(notes_path(ctx)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(folded),
        Err(e) => return Err(invalid(format!("Cannot read mutation.json: {e}."))),
    };
    let mut all = notes(&text, &invalid)?;
    // The file's own explanation of a mutant comes first.
    let own: std::collections::BTreeSet<String> =
        all.iter().map(|(mutant, _)| mutant.clone()).collect();
    all.extend(
        folded
            .into_iter()
            .filter(|(mutant, _)| !own.contains(mutant)),
    );
    Ok(all)
}

fn notes(
    text: &[u8],
    invalid: &dyn Fn(String) -> PackError,
) -> Result<Vec<(String, String)>, PackError> {
    let value: Value = serde_json::from_slice(text)
        .map_err(|e| invalid(format!("Invalid mutation.json: {e}.")))?;
    if value["schema"] != "adlc.mutation-notes/1" {
        return Err(invalid(
            "mutation.json needs schema adlc.mutation-notes/1.".into(),
        ));
    }
    value["explanations"]
        .as_array()
        .ok_or_else(|| invalid("mutation.json needs explanations.".into()))?
        .iter()
        .map(|v| {
            let mutant = field(v, "mutant").map_err(|e| invalid(e.message))?;
            let reason = field(v, "reason").map_err(|e| invalid(e.message))?;
            Ok((mutant.into(), reason.into()))
        })
        .collect()
}
fn valid_reason(reason: &str) -> bool {
    !reason.trim().is_empty() && reason.chars().count() <= 2000
}
fn unexplained(ctx: &Ctx, result: &Value) -> Result<Vec<Value>, PackError> {
    let notes = explanations(ctx)?;
    Ok(result["mutants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["outcome"] == "survived"
                && !notes
                    .iter()
                    .any(|(id, reason)| m["id"] == *id && valid_reason(reason))
        })
        .cloned()
        .collect())
}
/// The most surviving mutants that a run can pass with an explanation instead of a test.
pub const MAX_EXPLAINED: usize = 10;

/// Each surviving mutant that passes on an explanation, in result order, as
/// `{mutant, path, line, original, replacement, reason}`. The first valid reason for a
/// mutant counts.
fn explained(notes: &[(String, String)], result: &Value) -> Vec<Value> {
    result["mutants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["outcome"] == "survived")
        .filter_map(|m| {
            let (_, reason) = notes
                .iter()
                .find(|(id, reason)| m["id"] == *id && valid_reason(reason))?;
            Some(json!({
                "mutant": m["id"],
                "path": m["file"],
                "line": m["line"],
                "original": m["original"],
                "replacement": m["replacement"],
                "reason": reason.trim(),
            }))
        })
        .collect()
}

/// Refuse more explained survivors than [`MAX_EXPLAINED`].
fn explained_within_cap(explained: &[Value]) -> Result<(), PackError> {
    if explained.len() <= MAX_EXPLAINED {
        return Ok(());
    }
    Err(PackError::new(
        format!(
            "mutation.json explains {} surviving mutants. A run can explain at most {MAX_EXPLAINED}.",
            explained.len()
        ),
        format!(
            "Dispatch the builder to add tests that kill survivors until at most {MAX_EXPLAINED} need a reason. Then call done again."
        ),
    )
    .with_cause("mutants-survived"))
}

/// The explained survivors of the last passing mutation check of this run folder.
pub fn explained_survivors(run_dir: &Path) -> Vec<Value> {
    fs::read(run_dir.join("mutation/explained.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
        .unwrap_or_default()
}

/// The text of explained.json for `explained`.
fn explained_text(explained: &[Value]) -> String {
    json!(explained).to_string()
}

fn save_explained(state: &Path, explained: &[Value]) -> Result<(), PackError> {
    let file = state.join("explained.json");
    if explained.is_empty() {
        return match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(error(format!(
                "Cannot remove the saved mutation explanations: {e}."
            ))),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(state).map_err(|e| error(e.to_string()))?;
    fs::write(state.join("explained.json.tmp"), explained_text(explained))
        .and_then(|()| fs::rename(state.join("explained.json.tmp"), &file))
        .map_err(|e| error(format!("Cannot save mutation explanations: {e}.")))
}
pub fn survivors(top: &Path, run: &str, folder: &str, state: &Path) -> Option<(String, PathBuf)> {
    let file = state.join("mutation/result.json");
    let result = serde_json::from_slice::<Value>(&fs::read(&file).ok()?).ok()?;
    let ctx = Ctx {
        top,
        run,
        folder,
        run_dir: state,
        deadline: adlc_base::clock::now(),
        tests_required: false,
        config_only_no_test: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        retroactive: None,
        verification: Vec::new(),
        reuse: None,
        later_review: false,
        round_base: None,
    };
    let survivors = unexplained(&ctx, &result).ok()?;
    if survivors.is_empty() {
        return None;
    }
    let mut sources: Vec<&str> = survivors
        .iter()
        .filter_map(|m| m["file"].as_str())
        .collect();
    sources.sort_unstable();
    sources.dedup();
    // Suggestions come first, so a cut of a long survivor list keeps them.
    let lines = suggested_test_files(top, &sources, &run_owned_tests(top, state))
        .into_iter()
        .map(|suggestion| match suggestion {
            Suggestion::Add { source, test } => {
                format!("Add tests for {source} to {test}, which this run created.")
            }
            Suggestion::New {
                source,
                neighbor,
                name,
            } => format!("New test file for {source}: {name}, named after {neighbor}."),
        })
        .chain(survivors.iter().map(|m| {
            // A class-name test cannot prove the look, so a class-only survivor names the
            // explanation route (contract §6, "Mutation: style-only mutants").
            let style = if style_only::survivor(top, m) {
                format!(" It only picks CSS class names: when the repository does not want class-name tests, explain it in .adlc/changes/{folder}/mutation.json instead.")
            } else {
                String::new()
            };
            format!(
                "{} {}:{} {} → {}{style}",
                m["id"].as_str().unwrap_or(""),
                m["file"].as_str().unwrap_or(""),
                m["line"],
                m["original"],
                m["replacement"]
            )
        }));
    Some((lines.collect::<Vec<_>>().join("\n"), file))
}

/// The test files that this run created: the files that the input suggests for new tests.
fn run_owned_tests(top: &Path, state: &Path) -> Vec<String> {
    let (Ok(base), Ok(packs)) = (changes::base(state), manifest::builtin()) else {
        return vec![];
    };
    let Ok(paths) = changes::changed_files_in(top, state, &base) else {
        return vec![];
    };
    paths
        .into_iter()
        .filter(|path| !path.starts_with(".adlc/") && is_test(packs, path))
        .filter(|path| changes::existed_at_base(top, &base, path).is_ok_and(|existed| !existed))
        .filter(|path| top.join(path).is_file())
        .collect()
}

/// Where the tests for one survivor's source go.
#[derive(Debug, PartialEq, Eq)]
pub enum Suggestion {
    /// Add the tests to a test file that this run created.
    Add { source: String, test: String },
    /// Write the tests in a new file named after the neighboring test.
    New {
        source: String,
        neighbor: String,
        name: String,
    },
}

/// Suggest one place per source for the tests that kill its survivors. A run-owned test
/// file that names the source wins: mutation may add tests to it. Otherwise suggest a
/// new file named after the tracked test file that names the source. A source without
/// such a test gets no entry. The new name follows the neighbor's convention and must
/// still match a pack's `testFiles` globs.
pub fn suggested_test_files(top: &Path, sources: &[&str], owned: &[String]) -> Vec<Suggestion> {
    let Ok(packs) = manifest::builtin() else {
        return vec![];
    };
    let Ok(output) = changes::git(top, &["ls-files", "-z"]) else {
        return vec![];
    };
    if !output.status.success() {
        return vec![];
    }
    let tracked: Vec<String> = output
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .filter_map(|p| String::from_utf8(p.to_vec()).ok())
        .collect();
    let is_test = |path: &str| packs.iter().any(|pack| pack.is_test(path));
    sources
        .iter()
        .filter_map(|source| {
            let owned = owned.iter().filter(|path| tracked.contains(path));
            if let Some(test) = neighbor_test(source, owned.map(String::as_str), is_test) {
                return Some(Suggestion::Add {
                    source: (*source).to_owned(),
                    test: test.to_owned(),
                });
            }
            let neighbor = neighbor_test(source, tracked.iter().map(String::as_str), is_test)?;
            let name = new_test_name(neighbor, |path| {
                is_test(path) && !tracked.iter().any(|t| t == path)
            })?;
            Some(Suggestion::New {
                source: (*source).to_owned(),
                neighbor: neighbor.to_owned(),
                name,
            })
        })
        .collect()
}

fn split_name(path: &str) -> (&str, &str) {
    path.rfind('/')
        .map_or(("", path), |at| (&path[..at], &path[at + 1..]))
}

/// The test file whose name, before its first dot, is the source's stem with a common
/// test affix. The nearest folder wins, then the first path in sorted order.
fn neighbor_test<'a>(
    source: &str,
    tracked: impl Iterator<Item = &'a str>,
    is_test: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    let (folder, name) = split_name(source);
    let stem = name.split('.').next().filter(|stem| !stem.is_empty())?;
    let names_source = |head: &str| {
        head == stem
            || ["test_", "test-"]
                .iter()
                .any(|affix| head.strip_prefix(affix) == Some(stem))
            || ["_test", "-test", "Test", "Tests", "_spec", "-spec", "Spec"]
                .iter()
                .any(|affix| head.strip_suffix(affix) == Some(stem))
    };
    let shared = |other: &str| {
        folder
            .split('/')
            .zip(other.split('/'))
            .take_while(|(a, b)| a == b)
            .count()
    };
    tracked
        .filter(|path| *path != source && is_test(path))
        .filter(|path| names_source(split_name(path).1.split('.').next().unwrap_or("")))
        .min_by_key(|path| {
            let other = split_name(path).0;
            (other != folder, usize::MAX - shared(other), *path)
        })
}

/// Insert `mutation` after the neighbor's name before its first dot, joined the way the
/// neighbor joins words. Add a number when the name is taken.
fn new_test_name(neighbor: &str, free: impl Fn(&str) -> bool) -> Option<String> {
    let (folder, name) = split_name(neighbor);
    let (head, rest) = name
        .split_once('.')
        .map_or((name, String::new()), |(head, rest)| {
            (head, format!(".{rest}"))
        });
    let joiner = if head.contains('-') { '-' } else { '_' };
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    (1..10)
        .map(|n| {
            let number = if n == 1 { String::new() } else { n.to_string() };
            format!("{prefix}{head}{joiner}mutation{number}{rest}")
        })
        .find(|path| free(path))
}
pub fn check(ctx: &Ctx) -> Verdict {
    check_with_totals(ctx).err().unwrap_or(Verdict::Pass)
}

/// Return the totals from a passing check, without reading the status record.
/// A tool error of the built-in mutator is its refusal here, never a pass.
pub fn check_with_totals(ctx: &Ctx) -> Result<Value, Verdict> {
    let packs = manifest::builtin().map_err(Verdict::from)?;
    let git_config =
        config::test_git_config(ctx.top, config::At::Run(ctx.run_dir)).unwrap_or_default();
    command::with_default_git_config(git_config, || {
        check_inner(ctx, packs, &mut builtin_asset, true)
            .and_then(Checked::totals)
            .map_err(Verdict::from)
    })
}

/// The outcome of a check that did not refuse: the totals of a finished check, or the tool
/// error of a built-in mutator that failed to initialize the same way twice.
pub fn check_with_outcome(ctx: &Ctx) -> Result<MutationOutcome, Verdict> {
    check_with_mode(ctx, &Mode::On)
}

/// How the mutation step runs (contract §6, "Mutation: off").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// The step runs the mutants. It writes the preview first.
    On,
    /// The step runs no mutant. It writes the preview, and its totals hold `off` with the
    /// setting that turned mutation off, such as `personal`.
    Off { source: String },
}

/// [`check_with_outcome`] in `mode`. With [`Mode::Off`], the check runs every check that
/// comes before the mutants, writes the preview and passes with `off` in its totals.
pub fn check_with_mode(ctx: &Ctx, mode: &Mode) -> Result<MutationOutcome, Verdict> {
    let packs = manifest::builtin().map_err(Verdict::from)?;
    let git_config =
        config::test_git_config(ctx.top, config::At::Run(ctx.run_dir)).unwrap_or_default();
    command::with_default_git_config(git_config, || {
        check_inner_mode(ctx, packs, &mut builtin_asset, true, mode, false)
            .map(Checked::outcome)
            .map_err(Verdict::from)
    })
}

/// Run mutation's guards, lint and static checks without running or passing mutants.
/// Saved result and explanation bytes are never written by this check.
pub fn check_skip_preflight(ctx: &Ctx) -> Result<(), Verdict> {
    if !adlc_evidence::run_folder::valid(ctx.folder)
        || !adlc_evidence::run_folder::belongs(ctx.folder, ctx.run)
    {
        return Err(Verdict::from(error(
            "The mutation run folder does not belong to this run.",
        )));
    }
    let packs = manifest::builtin().map_err(Verdict::from)?;
    check_inner_mode(ctx, packs, &mut builtin_asset, true, &Mode::On, true)
        .and_then(|checked| checked.totals().map(|_| ()))
        .map_err(Verdict::from)
}

#[cfg(test)]
pub(crate) fn check_totals_with_packs(
    ctx: &Ctx,
    packs: &[Pack],
    mut read: impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
) -> Result<Value, Verdict> {
    check_inner(ctx, packs, &mut read, false)
        .and_then(Checked::totals)
        .map_err(Verdict::from)
}

#[cfg(test)]
pub(crate) fn check_with_packs(
    ctx: &Ctx,
    packs: &[Pack],
    mut read: impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
) -> Verdict {
    check_inner(ctx, packs, &mut read, false)
        .and_then(Checked::totals)
        .map_or_else(Verdict::from, |_| Verdict::Pass)
}

/// The check with `packs` as the built-in packs when `builtin` is set.
#[cfg(test)]
pub(crate) fn checked_with_packs(
    ctx: &Ctx,
    packs: &[Pack],
    builtin: bool,
    mut read: impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
) -> Result<Checked, Verdict> {
    check_inner(ctx, packs, &mut read, builtin).map_err(Verdict::from)
}
/// The reasons that a mutant finished on the classic path can carry. The first matching code
/// in this order is the most specific one.
pub(crate) const CLASSIC_NO_SWITCH_FORM: &str = "no-switch-form";
pub(crate) const CLASSIC_NO_TEMPLATE: &str = "no-template";
pub(crate) const CLASSIC_OUTSIDE_CODE: &str = "outside-code";
pub(crate) const CLASSIC_NOSWITCH: &str = "noswitch";
pub(crate) const CLASSIC_DOES_NOT_PARSE: &str = "does-not-parse";
pub(crate) const CLASSIC_DROPPED_BY_SYNTAX_CHECK: &str = "dropped-by-syntax-check";
pub(crate) const CLASSIC_BUILD_NOT_USED: &str = "build-not-used";
pub(crate) const CLASSIC_KEPT_NO_FULL_COMMAND: &str = "kept-selection-no-full-command";
pub(crate) const CLASSIC_VERDICT_UNDECIDED: &str = "verdict-undecided";
/// The closed set of classic-path reason codes.
pub(crate) const CLASSIC_REASONS: [&str; 9] = [
    CLASSIC_NO_SWITCH_FORM,
    CLASSIC_NO_TEMPLATE,
    CLASSIC_OUTSIDE_CODE,
    CLASSIC_NOSWITCH,
    CLASSIC_DOES_NOT_PARSE,
    CLASSIC_DROPPED_BY_SYNTAX_CHECK,
    CLASSIC_BUILD_NOT_USED,
    CLASSIC_KEPT_NO_FULL_COMMAND,
    CLASSIC_VERDICT_UNDECIDED,
];

/// Sets `classicReason` on each decided mutant of a classic path that has no saved reason.
/// Switched-path, pending and invalid mutants keep no reason.
fn assign_classic_reasons(
    mutants: &mut [adlc_mutator::Mutant],
    switch_files: &BTreeSet<String>,
    no_switch_files: &BTreeSet<String>,
    record: &Value,
) {
    for mutant in mutants {
        if mutant.outcome == "pending"
            || mutant.outcome == "invalid"
            || mutant.carried
            || matches!(
                mutant.path,
                Some(adlc_mutator::DecidedBy::Switch | adlc_mutator::DecidedBy::SwitchWhole)
            )
        {
            continue;
        }
        if mutant.classic_reason.is_some() {
            continue;
        }
        let reason = if !switch_files.contains(&mutant.file) {
            if no_switch_files.contains(&mutant.file) {
                CLASSIC_KEPT_NO_FULL_COMMAND
            } else {
                CLASSIC_NO_SWITCH_FORM
            }
        } else if let Some(absence) = mutant.switch_absence {
            absence.code()
        } else if let Some(code) = record["leftOut"][&mutant.id]
            .as_str()
            .filter(|code| CLASSIC_REASONS.contains(code))
        {
            code
        } else if record["dropped"]
            .as_object()
            .is_some_and(|dropped| dropped.contains_key(&mutant.id))
        {
            CLASSIC_DROPPED_BY_SYNTAX_CHECK
        } else if record["status"] != "ready" || record["note"].is_string() {
            CLASSIC_BUILD_NOT_USED
        } else {
            CLASSIC_VERDICT_UNDECIDED
        };
        mutant.classic_reason = Some(reason.to_owned());
    }
}

/// Counts the classic-path reasons of the mutants, by reason code.
pub(crate) fn classic_reason_counts(mutants: &[Value]) -> Value {
    let mut counts = BTreeMap::<&str, u64>::new();
    for mutant in mutants {
        if let Some(reason) = mutant["classicReason"]
            .as_str()
            .filter(|reason| CLASSIC_REASONS.contains(reason))
        {
            *counts.entry(reason).or_default() += 1;
        }
    }
    json!(counts)
}

/// The step-summary sentence about the classic path. Empty when no mutant used it.
fn classic_summary(result: &Value) -> String {
    let mutants = result["mutants"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let counts = classic_reason_counts(mutants);
    let Some(counts) = counts.as_object() else {
        return String::new();
    };
    let total: u64 = counts.values().filter_map(Value::as_u64).sum();
    if total == 0 {
        return String::new();
    }
    let reasons = counts
        .iter()
        .map(|(reason, count)| format!("{reason}: {}", count.as_u64().unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(" Classic path: {total} mutants ({reasons}).")
}

fn reuse_outcome(mutant: &mut adlc_mutator::Mutant, old: &Value) -> Result<(), PackError> {
    mutant.outcome = field(old, "outcome")?.into();
    if mutant.outcome != "pending" {
        mutant.ms = old["ms"].as_u64().unwrap_or(0).into();
        mutant.timeout_ms = old["timeoutMs"].as_u64().unwrap_or(0).into();
        mutant.command = old["command"].as_str().map(str::to_owned);
        mutant.tests = serde_json::from_value(old["tests"].clone()).ok();
        mutant.carried = old["carried"] == true;
        mutant.killing_file = serde_json::from_value(old["killingFile"].clone()).ok();
        mutant.killing_file_identity =
            serde_json::from_value(old["killingFileIdentity"].clone()).ok();
        mutant.killing_test = serde_json::from_value(old["killingTest"].clone()).ok();
        mutant.build_ms = old["buildMs"].as_u64().map(u128::from);
        mutant.test_ms = old["testMs"].as_u64().map(u128::from);
        mutant.syntax_check = serde_json::from_value(old["syntaxCheck"].clone()).ok();
        mutant.stopped_at = old["stoppedAt"].as_str().map(str::to_owned);
        mutant.path = serde_json::from_value(old["path"].clone()).ok();
        mutant.classic_reason = old["classicReason"].as_str().map(str::to_owned);
        mutant.reach = serde_json::from_value(old["reach"].clone()).ok();
    }
    Ok(())
}
/// The time left for the pending mutants, so the agent and the owner can plan around it.
/// Each pending mutant counts at the mean time of the mutants that this run finished.
/// Before any finished, it counts at the selected baseline as an upper bound, without rebuilds.
pub(crate) fn estimate(result: &Value, pending: usize, budget: Duration) -> String {
    let (total, each, basis, _) = remaining_ms(result, pending);
    // The work after the mutants keeps a 60 s reserve in each call.
    let per_call = u64::try_from(budget.as_millis())
        .unwrap_or(u64::MAX)
        .saturating_sub(60_000)
        .max(1);
    format!(
        " Estimated time left: about {} min for {pending} pending mutants at about {} s each ({basis}), over about {} more done calls.",
        total.div_ceil(60_000).max(1),
        each.div_ceil(1000),
        total.div_ceil(per_call).max(1)
    )
}

/// The count and total milliseconds of mutants that finished in `result` itself, carried
/// mutants left out.
fn finished_in_result(result: &Value) -> (u64, u64) {
    let mut count = 0u64;
    let mut total_ms = 0u64;
    for mutant in result["mutants"].as_array().into_iter().flatten() {
        if mutant["outcome"] != "pending"
            && mutant["carried"] != true
            && mutant["command"].is_string()
            && let Some(ms) = mutant["ms"].as_u64()
        {
            count = count.saturating_add(1);
            total_ms = total_ms.saturating_add(ms);
        }
    }
    (count, total_ms)
}

/// The finished mutant count and total milliseconds from earlier cache keys of this run,
/// saved in `priorFinished` of `result.json`.
fn prior_finished_in(result: &Value) -> (u64, u64) {
    match (
        result["priorFinished"]["count"].as_u64(),
        result["priorFinished"]["ms"].as_u64(),
    ) {
        (Some(count), Some(ms)) if count > 0 => (count, ms),
        _ => (0, 0),
    }
}

/// Carries forward the finished mutant timing of earlier cache keys of the run.
/// Resuming the same key keeps its saved `priorFinished`; starting a new key adds the
/// mutants that finished in the previous saved result.
pub(crate) fn prior_finished_from(cached: Option<&Value>, reuse: bool) -> Option<(u64, u64)> {
    let cached = cached?;
    let (prior_count, prior_ms) = prior_finished_in(cached);
    let (count, ms) = if reuse {
        (prior_count, prior_ms)
    } else {
        let (done_count, done_ms) = finished_in_result(cached);
        (
            prior_count.saturating_add(done_count),
            prior_ms.saturating_add(done_ms),
        )
    };
    (count > 0).then_some((count, ms))
}

/// The finished mutant count and total milliseconds across this run: earlier keys of the run
/// plus the mutants finished in `result`.
fn finished_mutants(result: &Value) -> (u64, u64) {
    let (prior_count, prior_ms) = prior_finished_in(result);
    let (current_count, current_ms) = finished_in_result(result);
    (
        prior_count.saturating_add(current_count),
        prior_ms.saturating_add(current_ms),
    )
}

/// The time left for `pending` mutants, as [`estimate`] counts it: the total, the time of
/// each, what that time comes from, and whether it is a baseline upper bound.
fn remaining_ms(result: &Value, pending: usize) -> (u64, u64, String, bool) {
    let (count, total_ms) = finished_mutants(result);
    let (each, basis, from_baseline) = match total_ms.checked_div(count) {
        Some(mean) => (mean, format!("the mean of {count} finished mutants"), false),
        None => {
            let (ms, classic) = baseline_of(result);
            (
                ms,
                if classic {
                    "upper bound from the baseline test run, without rebuilds"
                } else {
                    "upper bound from the baseline on the switched copy, without rebuilds"
                }
                .to_owned(),
                true,
            )
        }
    };
    (
        each.saturating_mul(u64::try_from(pending).unwrap_or(u64::MAX)),
        each,
        basis,
        from_baseline,
    )
}

fn no_progress(mutant: &Value, baseline: Duration) -> PackError {
    let received = mutant["timeoutMs"].as_u64().unwrap_or(0);
    if received == 0 {
        return PackError::new(
            "No time was left for mutants after the baseline and syntaxCheck; no mutant started in this call.",
            "Call done to continue. The next call reuses the saved baseline and gives mutants nearly the whole budget.",
        );
    }
    PackError::new(
        format!(
            "No mutant finished in this call. Mutant `{}` has a full limit of {} ms and received {} ms; it stays pending.",
            mutant["id"].as_str().unwrap_or(""),
            timeout(baseline).as_millis(),
            received
        ),
        "Call done to continue the saved mutation run. If it is cut again, the mutant may hang longer than one call allows; reduce the load or ask the owner to stop the run with the `confirm` action, kind `stop`.",
    )
}
/// True when `cached` is the saved run of `key` with this binary. Its classic baseline either
/// passed, with its `baselineMs`, or is still owed, with `baselineMs` set to `null`.
pub(crate) fn resumes(cached: Option<&Value>, key: &str) -> bool {
    cached.is_some_and(|v| {
        v["key"] == key
            && v["binaryVersion"] == crate::binary_version()
            && v.get("baselineMs")
                .is_some_and(|ms| ms.is_u64() || ms.is_null())
    })
}

/// The baseline time that the estimates and the limit of a saved result use: the classic
/// baseline, or before it ran, the baseline on the switched copy.
fn baseline_of(result: &Value) -> (u64, bool) {
    match result["baselineMs"].as_u64() {
        Some(ms) => (ms, true),
        None => (result["switchedBaselineMs"].as_u64().unwrap_or(0), false),
    }
}

const MS_PER_MINUTE: u64 = 60_000;

/// The runaway pause of one call that reaches the mutants (contract, "Mutation: runaway
/// pause"). All times are wall-clock milliseconds of the cache key, over all its calls.
struct Runaway {
    /// The limit: `mutation.runawayMinutes`, or two step budgets.
    limit_ms: u64,
    /// The wall time that the key may reach before the next pause, once a call checked it.
    allowed_ms: Option<u64>,
    /// The wall time that the key has spent, this call's included.
    spent_ms: u64,
    /// The baseline time of each pending mutant, added up.
    estimate_ms: u64,
    /// The owner's answer to an earlier pause of the run, for every key of the run.
    owner: Owner,
}

/// The owner's answer to the runaway pause. It holds for the whole run, also for a new cache
/// key, such as one that a new binary gives (contract, "Mutation: runaway pause").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The owner has not answered a pause of this run.
    #[default]
    Unanswered,
    /// `retry`: the owner accepted an estimate of `accepted_ms`. The first check of a new key
    /// pauses only when its estimate is more than one limit beyond it.
    Retry { accepted_ms: u64 },
    /// `continue`: no check pauses again in this run.
    Continue,
}

/// The estimate of the last pause, which a `retry` accepts. In the `mutation` folder of the
/// run.
const PAUSE_FILE: &str = "runaway-pause.json";
/// The owner's answer to the runaway pause. In the `mutation` folder of the run.
const ANSWER_FILE: &str = "runaway-answer.json";

impl Owner {
    /// The saved answer in the `mutation` folder `state`. A missing or unreadable file is no
    /// answer.
    fn read(state: &Path) -> Owner {
        let Some(saved) = fs::read(state.join(ANSWER_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            return Owner::Unanswered;
        };
        match (saved["choice"].as_str(), saved["acceptedMs"].as_u64()) {
            (Some("continue"), _) => Owner::Continue,
            (Some("retry"), Some(accepted_ms)) => Owner::Retry { accepted_ms },
            _ => Owner::Unanswered,
        }
    }
}

/// Saves the estimate of a runaway pause, so that the owner's `retry` can accept it.
fn save_pause(state: &Path, estimate_ms: u64) -> Result<(), PackError> {
    fs::create_dir_all(state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(
        &state.join(PAUSE_FILE),
        json!({"estimateMs": estimate_ms}).to_string().as_bytes(),
    )
    .map_err(|e| error(format!("Cannot save the runaway pause: {e}.")))
}

/// Records the owner's `choice`, `retry` or `continue`, at the runaway pause of the run in
/// `run_dir`. A `retry` accepts the estimate of the last pause. Without an unanswered pause,
/// such as at a handover for another cause, nothing changes.
pub fn record_owner_answer(run_dir: &Path, choice: &str) -> Result<(), PackError> {
    record_answer_by(run_dir, choice, "owner")
}

/// Records `choice` as [`record_owner_answer`] does, with `by`: who answered the pause, such
/// as `owner` or `leader`. The budget reads only the choice.
pub fn record_answer_by(run_dir: &Path, choice: &str, by: &str) -> Result<(), PackError> {
    let state = run_dir.join("mutation");
    let pause = state.join(PAUSE_FILE);
    let Some(estimate_ms) = fs::read(&pause)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|saved| saved["estimateMs"].as_u64())
    else {
        return Ok(());
    };
    let mut answer = match (choice, Owner::read(&state)) {
        (_, Owner::Continue) | ("continue", _) => json!({"choice": "continue"}),
        ("retry", Owner::Retry { accepted_ms }) => {
            json!({"choice": "retry", "acceptedMs": accepted_ms.max(estimate_ms)})
        }
        ("retry", Owner::Unanswered) => json!({"choice": "retry", "acceptedMs": estimate_ms}),
        _ => return Ok(()),
    };
    // The owner's answer keeps its earlier shape; any other answerer is named.
    if by != "owner" {
        answer["by"] = json!(by);
    }
    adlc_evidence::write_atomic(&state.join(ANSWER_FILE), answer.to_string().as_bytes()).map_err(
        |e| {
            error(format!(
                "Cannot save the owner's answer to the runaway pause: {e}."
            ))
        },
    )?;
    fs::remove_file(&pause)
        .map_err(|e| error(format!("Cannot clear the answered runaway pause: {e}.")))
}

impl Runaway {
    /// The refusal that pauses the run and its accepted estimate, or `None`. Either way,
    /// `result` gets the wall time that the key may reach before the next pause: the time
    /// spent, the time that the estimate leaves and one more limit.
    fn check(&self, result: &mut Value, budget: Duration) -> Option<(PackError, u64)> {
        let mutants = result["mutants"].as_array().cloned().unwrap_or_default();
        let total = mutants.len();
        let pending = mutants.iter().filter(|m| m["outcome"] == "pending").count();
        let (left_ms, _, _, _) = remaining_ms(result, pending);
        let (finished_count, _) = finished_mutants(result);
        let (first_estimate_ms, first_from_baseline) = if finished_count > 0 {
            (left_ms, false)
        } else {
            (self.estimate_ms, true)
        };
        let (pause, projected_ms) = match self.allowed_ms {
            // The first check of the key: the estimate decides.
            None => (
                self.limit_ms == 0 || first_estimate_ms > self.limit_ms,
                first_estimate_ms,
            ),
            // A later call: the wall time decides. A limit of 0 asked before the first
            // mutant, and asks no more.
            Some(allowed) => (self.limit_ms > 0 && self.spent_ms >= allowed, left_ms),
        };
        // The owner's answer to an earlier pause of the run holds for a new key too.
        let pause = pause
            && match self.owner {
                Owner::Unanswered => true,
                Owner::Continue => false,
                Owner::Retry { accepted_ms } => {
                    self.allowed_ms.is_some()
                        || first_estimate_ms > accepted_ms.saturating_add(self.limit_ms)
                }
            };
        let pause_estimate_ms = projected_ms.max(left_ms);
        result["runawayAllowedMs"] = json!(
            self.spent_ms
                .saturating_add(pause_estimate_ms)
                .saturating_add(self.limit_ms)
        );
        if !pause {
            return None;
        }
        let minutes = |ms: u64| ms.div_ceil(MS_PER_MINUTE);
        let limit_minutes = self.limit_ms as f64 / MS_PER_MINUTE as f64;
        let progress = if self.allowed_ms.is_none() {
            if first_from_baseline {
                format!(
                    "Mutation paused before running {pending} pending mutants. Estimated time (upper bound from baseline): about {} min; limit: {limit_minutes:.2} min.",
                    minutes(first_estimate_ms)
                )
            } else {
                format!(
                    "Mutation paused before running {pending} pending mutants. Estimated time: about {} min (mean of {finished_count} finished mutants); limit: {limit_minutes:.2} min.",
                    minutes(first_estimate_ms)
                )
            }
        } else {
            format!(
                "Mutation paused after about {} min of wall time, with {} of {total} mutants done and {pending} pending; limit: {limit_minutes:.2} min beyond the estimate.",
                minutes(self.spent_ms),
                total - pending
            )
        };
        let mut message = format!(
            "{progress}\n{}",
            estimate(result, pending, budget).trim_start()
        );
        let reasons = slow_reasons(result);
        if !reasons.is_empty() {
            message.push_str("\nWhy it is slow:");
            for reason in reasons {
                message.push_str(&format!("\n- {reason}"));
            }
        }
        Some((
            PackError::new(
                message,
                "Decide whether the estimated time is acceptable before retrying.",
            )
            .with_cause(RUNAWAY_CAUSE),
            pause_estimate_ms,
        ))
    }
}

/// Why the paths that choose the tests of a mutant were not used, each with its fix, for the
/// runaway pause. Empty when every path was used or none was tried.
fn slow_reasons(result: &Value) -> Vec<String> {
    let mut reasons = Vec::new();
    if result["switched"]["status"] == "unavailable"
        && let Some(note) = result["switched"]["note"].as_str()
    {
        reasons.push(format!("Switched build not used: {note}"));
    }
    for (command, record) in result["coverage"].as_object().into_iter().flatten() {
        if record["status"] == "unavailable"
            && let Some(note) = record["note"].as_str()
        {
            reasons.push(format!("Covering tests not used for `{command}`: {note}"));
        }
    }
    if let Some(reason) = result["relatedUnavailable"].as_str() {
        reasons.push(format!("Related tests unavailable: {reason}."));
    }
    reasons
}

pub(crate) fn pending_result(
    result: &Value,
    reuse: bool,
    completed_before: usize,
    budget: Duration,
) -> Result<(), PackError> {
    let mutants = result["mutants"]
        .as_array()
        .ok_or_else(|| error("Mutation result needs mutants."))?;
    let pending = mutants.iter().filter(|m| m["outcome"] == "pending").count();
    if pending == 0 {
        return Ok(());
    }
    crate::trace::cause("mutants-pending");
    if mutants.len() - pending <= completed_before {
        let mutant = mutants
            .iter()
            .find(|m| m["outcome"] == "pending")
            .expect("pending mutant");
        let mut error = no_progress(mutant, Duration::from_millis(baseline_of(result).0));
        error.message.push_str(&estimate(result, pending, budget));
        return Err(error);
    }
    let mut error = PackError::new(
        format!(
            "Ran {} of {} mutants; call done to continue.{}",
            mutants.len() - pending,
            mutants.len(),
            estimate(result, pending, budget)
        ),
        "Call done to continue the saved mutation run.",
    );
    if reuse {
        error.kind = crate::ErrorKind::Progressed;
    }
    Err(error)
}

/// One survivor as the refusal of the step lists it: `<id> (<original> → <replacement>)`.
fn survivor_entry(id: &str, original: &str, replacement: &str) -> String {
    format!("{id} ({original} → {replacement})")
}

/// The line that the step prints when a mutant survives, before the other mutants finish.
/// It holds the same entry as the refusal at the end of the step.
fn survivor_line(mutant: &adlc_mutator::Mutant) -> String {
    format!(
        "Mutant survived at {}:{}: {}",
        mutant.file,
        mutant.line,
        survivor_entry(&mutant.id, &mutant.original, &mutant.replacement)
    )
}

#[cfg(test)]
thread_local! {
    /// The survivor lines that this test thread printed, in order.
    pub(crate) static REPORTED_SURVIVORS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Prints a survivor as soon as it has its outcome, so the agent can start on its tests while
/// the other mutants run. Other outcomes print nothing.
pub(crate) fn report_survivor(mutant: &adlc_mutator::Mutant) {
    if mutant.outcome != "survived" {
        return;
    }
    let line = survivor_line(mutant);
    // stdout carries only the JSON verdict.
    eprintln!("{line}");
    #[cfg(test)]
    REPORTED_SURVIVORS.with(|lines| lines.borrow_mut().push(line));
}

fn summary(ctx: &Ctx, message: &str) -> Result<(), PackError> {
    let state = ctx.run_dir.join("mutation");
    fs::create_dir_all(&state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(
        &state.join("summary.json"),
        json!({"message":message}).to_string().as_bytes(),
    )
    .map_err(|e| error(format!("Cannot save mutation summary: {e}.")))?;
    // The existing verdict has no success payload. Keep stdout JSON-only.
    eprintln!("{message}");
    Ok(())
}

/// Keeps the saved result of an earlier cache key in `previous.json` before a new
/// key replaces `result.json`. Without a saved result, no earlier evidence is kept.
fn keep_previous(state: &Path, cached: Option<&Value>) -> Result<(), PackError> {
    let path = state.join("previous.json");
    let Some(cached) = cached else {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(error(format!(
                "Cannot clear the earlier mutation result: {e}."
            ))),
            _ => Ok(()),
        };
    };
    fs::create_dir_all(state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&path, format!("{cached}\n").as_bytes())
        .map_err(|e| error(format!("Cannot keep the earlier mutation result: {e}.")))
}

fn save_totals(state: &Path, totals: &Value) -> Result<(), PackError> {
    fs::create_dir_all(state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&state.join("totals.json"), totals.to_string().as_bytes())
        .map_err(|e| error(format!("Cannot save mutation totals: {e}.")))
}

pub use adlc_mutator::{Leftover, Pending};
/// The mutant journal left in a run folder, read without changing any file.
pub fn leftover(top: &Path, run_dir: &Path) -> Result<Option<Pending>, MutatorError> {
    adlc_mutator::pending(top, &run_dir.join("mutation"))
}
/// Restore a leftover mutant under the contract's recovery rules.
pub fn recover_leftover(top: &Path, run_dir: &Path) -> Result<(), MutatorError> {
    adlc_mutator::recover(top, &run_dir.join("mutation"))
}
pub fn totals(run_dir: &Path) -> Option<Value> {
    let totals: Value =
        serde_json::from_slice(&fs::read(run_dir.join("mutation/totals.json")).ok()?).ok()?;
    // `cached`, `rechecked`, `new`, `classicReasons` and `ciOnly` are optional: a saved totals
    // file from before they existed lacks them.
    let optional = ["cached", "rechecked", "new"];
    let notice = totals.get("nothingToMutate");
    let present = optional
        .iter()
        .filter(|field| totals.get(**field).is_some())
        .collect::<Vec<_>>();
    let classic = totals.get("classicReasons").is_some();
    let ci_only = totals.get("ciOnly").is_some();
    let fields = totals.as_object()?.len();
    (fields
        == 5 + present.len()
            + usize::from(notice.is_some())
            + usize::from(classic)
            + usize::from(ci_only)
        && notice.is_none_or(Value::is_string)
        && ["selected", "run", "carriedOver", "ms"]
            .iter()
            .chain(present)
            .all(|field| totals[field].is_u64())
        && (!classic
            || totals["classicReasons"]
                .as_object()
                .is_some_and(|reasons| reasons.values().all(Value::is_u64)))
        && (!ci_only
            || totals["ciOnly"]
                .as_array()
                .is_some_and(|paths| paths.iter().all(Value::is_string)))
        && totals["skipped"].as_object()?.values().all(Value::is_u64))
    .then_some(totals)
}

fn checked_totals(mut totals: Value, ctx: &Ctx) -> Value {
    if let Some(tree) = &ctx.built_tree {
        totals["staticCheckBase"] = json!(tree);
    }
    totals
}

fn skipped(ctx: &Ctx, started: Instant) -> Result<Value, PackError> {
    // A skipped check has no survivor, so it lists none of an older call.
    save_explained(&ctx.run_dir.join("mutation"), &[])?;
    let mut totals = report(&Value::Null, 0);
    totals["ms"] = json!(adlc_base::clock::since(started).as_millis());
    save_totals(&ctx.run_dir.join("mutation"), &totals)?;
    summary(
        ctx,
        &format!(
            "Mutation skipped: the sealed ticket and verified run evidence do not require tests. 0 selected, 0 run, 0 carried over, 0 cached, 0 rechecked, 0 new, {} ms. Skipped files by reason: {{}}.",
            totals["ms"]
        ),
    )?;
    Ok(checked_totals(totals, ctx))
}

pub(crate) fn report(result: &Value, run: usize) -> Value {
    let mutants = result["mutants"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let carried_over = mutants.iter().filter(|m| m["carried"] == true).count();
    let mut skipped = BTreeMap::<&str, usize>::new();
    for entry in result["skipped"].as_array().into_iter().flatten() {
        if let Some(reason) = entry["reason"].as_str() {
            *skipped.entry(reason).or_default() += 1;
        }
    }
    // Finished mutants that neither ran in this call nor carried over came from
    // the saved result of the same build and run.
    let finished = mutants
        .iter()
        .filter(|m| m["outcome"] != "pending" && m["carried"] != true)
        .count();
    let cached = finished.saturating_sub(run);
    let (new, rechecked) = incremental::counts(mutants);
    let mut totals = json!({"selected":mutants.len(), "run":run, "carriedOver":carried_over, "cached":cached,
        "rechecked":rechecked, "new":new, "skipped":skipped, "ms":result["ms"].as_u64().unwrap_or(0),
        "classicReasons":classic_reason_counts(mutants)});
    if let Some(paths) = result["ciOnly"]
        .as_array()
        .filter(|paths| !paths.is_empty())
    {
        totals["ciOnly"] = json!(paths);
    }
    totals
}

const LINT_HANDOFF_RESERVE: Duration = Duration::from_secs(60);

/// The time the work after the mutator loop needs: `frozen.verify`, the change
/// snapshot, the summary and the freeze. That work cannot be interrupted, so it
/// starts only when this much of the hard deadline is left.
const POST_MUTANT_RESERVE: Duration = Duration::from_secs(60);

#[cfg(test)]
thread_local! {
    static STALL_AFTER_MUTANTS: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    static STALL_MARKER: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Tests stall the call after the mutator loop, as slow mutants would.
#[cfg(test)]
pub(crate) fn set_stall_after_mutants(stall: Option<Duration>) {
    STALL_AFTER_MUTANTS.with(|hook| hook.set(stall));
}

/// Tests write this marker when the stall starts, so a helper thread can move the clock.
#[cfg(test)]
pub(crate) fn set_stall_marker(marker: Option<std::path::PathBuf>) {
    STALL_MARKER.with(|hook| *hook.borrow_mut() = marker);
}

fn stall_after_mutants() {
    #[cfg(test)]
    if let Some(stall) = STALL_AFTER_MUTANTS.with(std::cell::Cell::get) {
        let deadline = adlc_base::clock::now() + stall;
        STALL_MARKER.with(|hook| {
            if let Some(marker) = hook.borrow().as_ref() {
                let _ = std::fs::write(marker, "stall");
            }
        });
        adlc_base::clock::wait_until(deadline);
    }
}

fn post_mutant_reserve_spent(ctx: &Ctx) -> bool {
    ctx.deadline
        .saturating_duration_since(adlc_base::clock::now())
        < POST_MUTANT_RESERVE
}

fn post_mutant_cut(ran_mutants: bool) -> PackError {
    let message = format!(
        "Every mutant has an outcome, but less than {} s of the step budget is left for the checks after them.",
        POST_MUTANT_RESERVE.as_secs()
    );
    if ran_mutants {
        let mut error = PackError::new(message, "Call done to finish the saved mutation run.");
        error.kind = crate::ErrorKind::Progressed;
        return error;
    }
    PackError::new(
        message,
        "The work before the mutants used most of the step budget. Make the test command, the static checks or the new-test lint finish sooner, then call done again.",
    )
    .with_cause("budget-exhausted")
}

#[cfg(test)]
thread_local! {
    static LINT_CLOCK_AFTER_CLEAN: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    static GROW_TEST_AFTER_LINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn set_lint_clock_after_clean(offset: Option<Duration>) {
    LINT_CLOCK_AFTER_CLEAN.with(|clock| clock.set(offset));
}

#[cfg(test)]
pub(crate) fn set_grow_test_after_lint(grow: bool) {
    GROW_TEST_AFTER_LINT.with(|hook| hook.set(grow));
}

fn lint_handoff_now() -> Instant {
    let now = adlc_base::clock::now();
    #[cfg(test)]
    if let Some(offset) = LINT_CLOCK_AFTER_CLEAN.with(std::cell::Cell::get) {
        return now + offset;
    }
    now
}

fn lint_cut(path: &str, no_progress: bool) -> PackError {
    if no_progress {
        return PackError::new(
            format!(
                "Lint could not finish new test `{path}` within the step budget; no file was recorded clean."
            ),
            "Please split or simplify the test file, then call done again.",
        );
    }
    let mut error = PackError::new(
        "Lint of new test files was cut to preserve the step budget; call done to continue.",
        "Call done to continue linting the new test files.",
    );
    error.kind = crate::ErrorKind::Progressed;
    error
}

fn lint_key_part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn lint_new_tests(
    ctx: &Ctx,
    packs: &[Pack],
    paths: &[String],
    grown: &BTreeMap<String, BTreeSet<usize>>,
    before: &Value,
    base: &str,
) -> Result<(), PackError> {
    if paths.is_empty() {
        return Ok(());
    }
    let began_with_half_budget = ctx
        .deadline
        .saturating_duration_since(adlc_base::clock::now())
        >= crate::steps::step_budget(ctx.top, ctx.run_dir) / 2;
    let deadline = ctx
        .deadline
        .checked_sub(Duration::from_secs(2))
        .unwrap_or_else(adlc_base::clock::now);
    let cut = |path: &str, linted: bool| lint_cut(path, began_with_half_budget && !linted);
    let check_deadline = || {
        if adlc_base::clock::now() >= deadline {
            Err(cut(&paths[0], false))
        } else {
            Ok(())
        }
    };
    check_deadline()?;
    let overrides = config::static_checks(ctx.top, config::At::Run(ctx.run_dir), packs)?;
    let resolver = Resolver::new(ctx.top, base, &overrides);
    let choice = crate::rule_packs::at_base(ctx.top, base)?;
    let mut selected = Vec::new();
    let mut hash = Sha256::new();
    lint_key_part(&mut hash, crate::binary_version().as_bytes());
    lint_key_part(&mut hash, adlc_lint::COMMON_RULES.as_bytes());
    for pack in packs {
        check_deadline()?;
        lint_key_part(&mut hash, pack.id.as_bytes());
        lint_key_part(
            &mut hash,
            &serde_json::to_vec(&pack.test_files).expect("test globs serialize"),
        );
        let mut docs = Vec::new();
        for check in pack
            .static_checks
            .iter()
            .filter(|check| check.test_first.is_some())
        {
            if let Some(file) = &check.lint {
                let key = format!("{}/{}", pack.id, check.id);
                let source = resolver.resolve(&key, check).source;
                docs.extend(crate::steps::test_lint_docs(pack, file, source, &choice)?);
            }
        }
        for doc in &docs {
            lint_key_part(&mut hash, doc.source.as_bytes());
            lint_key_part(&mut hash, doc.text.as_bytes());
            lint_key_part(
                &mut hash,
                &serde_json::to_vec(&doc.files).expect("document globs serialize"),
            );
            for grammar in &doc.grammars {
                lint_key_part(&mut hash, grammar.name.as_bytes());
                lint_key_part(
                    &mut hash,
                    &serde_json::to_vec(&grammar.files).expect("grammar globs serialize"),
                );
                lint_key_part(&mut hash, &grammar.bytes);
            }
        }
        selected.push((pack, docs));
    }
    let key = adlc_evidence::lower_hex(&hash.finalize());
    let state = ctx.run_dir.join("mutation");
    let cache_path = state.join("lint-clean.json");
    let saved: Value = fs::read(&cache_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let clean: BTreeMap<String, String> = if saved["key"] == key {
        serde_json::from_value(saved["files"].clone()).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    check_deadline()?;
    let group_for = |path: &str| {
        selected
            .iter()
            .enumerate()
            .filter_map(|(index, (pack, _))| pack.is_test(path).then_some(index))
            .collect::<Vec<_>>()
    };
    let mut groups: BTreeMap<Vec<usize>, Vec<String>> = BTreeMap::new();
    for path in paths {
        check_deadline()?;
        groups
            .entry(group_for(path))
            .or_default()
            .push(path.clone());
    }
    // Only files without a clean record for their current bytes go to the linter.
    let mut work = lint_worker::Work {
        top: ctx.top.to_path_buf(),
        groups: Vec::new(),
        files: Vec::new(),
        #[cfg(test)]
        hold: None,
    };
    let mut group_index = BTreeMap::<Vec<usize>, usize>::new();
    for path in paths {
        check_deadline()?;
        let digest = before["files"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|file| file["path"] == *path)
            .and_then(|file| file["sha256"].as_str())
            .ok_or_else(|| error(format!("Cannot identify new test `{path}`.")))?;
        let file = lint_worker::File {
            path: path.clone(),
            digest: digest.to_owned(),
            group: 0,
            added: grown.get(path).cloned(),
        };
        if clean.get(path) == Some(&file.clean_record()) {
            continue;
        }
        let members = group_for(path);
        let group = *group_index.entry(members.clone()).or_insert_with(|| {
            work.groups.push(lint_worker::Group {
                docs: members
                    .iter()
                    .flat_map(|&index| {
                        let (pack, docs) = &selected[index];
                        docs.iter().map(|doc| lint_worker::GroupDoc {
                            pack: pack.id.clone(),
                            doc: doc.clone(),
                        })
                    })
                    .collect(),
                selectors: groups[&members].clone(),
            });
            work.groups.len() - 1
        });
        work.files.push(lint_worker::File { group, ..file });
    }
    let mut record = LintProgress {
        ctx,
        key,
        clean,
        state,
        cache_path,
        current: paths[0].clone(),
        linted: false,
        deadline,
    };
    let reserve = ctx
        .deadline
        .checked_sub(LINT_HANDOFF_RESERVE)
        .unwrap_or(deadline)
        .min(deadline);
    let end = if work.files.is_empty() {
        lint_worker::End::Done
    } else if let Some(command) = lint_worker::worker_command() {
        lint_worker::run(command, &work, deadline, reserve, &mut record)?
    } else {
        lint_worker::lint_files(&work, deadline, reserve, &mut record)?
    };
    if matches!(end, lint_worker::End::Cut)
        || adlc_base::clock::now() >= deadline
        || (record.linted && lint_worker::Sink::reserve_spent(&record))
    {
        return Err(cut(&record.current, record.linted));
    }
    Ok(())
}

/// The parent's progress for one call. Only the parent writes `lint-clean.json`.
struct LintProgress<'a> {
    ctx: &'a Ctx<'a>,
    key: String,
    clean: BTreeMap<String, String>,
    state: PathBuf,
    cache_path: PathBuf,
    current: String,
    linted: bool,
    deadline: Instant,
}

impl LintProgress<'_> {
    fn save(&mut self, file: &lint_worker::File) -> Result<(), PackError> {
        self.clean.insert(file.path.clone(), file.clean_record());
        fs::create_dir_all(&self.state).map_err(|e| error(e.to_string()))?;
        adlc_evidence::write_atomic(
            &self.cache_path,
            json!({"key": self.key, "files": self.clean})
                .to_string()
                .as_bytes(),
        )
        .map_err(|e| error(format!("Cannot save clean lint progress: {e}.")))?;
        self.linted = true;
        Ok(())
    }
}

impl lint_worker::Sink for LintProgress<'_> {
    fn file(&mut self, path: &str) {
        self.current = path.to_owned();
    }
    fn reserve_spent(&self) -> bool {
        self.ctx
            .deadline
            .saturating_duration_since(lint_handoff_now())
            < LINT_HANDOFF_RESERVE
    }
    fn clean(&mut self, file: &lint_worker::File) -> Result<(), PackError> {
        self.save(file)
    }
}

impl lint_worker::Parent for LintProgress<'_> {
    fn file(&mut self, path: &str) {
        self.current = path.to_owned();
    }
    fn kill_at(&self) -> Instant {
        if self.linted {
            let reserve = self
                .ctx
                .deadline
                .checked_sub(LINT_HANDOFF_RESERVE)
                .unwrap_or(self.deadline);
            // The test clock moves the handoff check, so it moves the kill too.
            let shift = lint_handoff_now().saturating_duration_since(adlc_base::clock::now());
            reserve
                .checked_sub(shift)
                .unwrap_or_else(adlc_base::clock::now)
                .min(self.deadline)
        } else {
            self.deadline
        }
    }
    fn clean(&mut self, file: &lint_worker::File) -> Result<(), PackError> {
        self.save(file)
    }
}

/// `builtin` tells that `packs` and `read` are the packs and assets of this binary. Only
/// their mutator can give a tool error.
fn check_inner(
    ctx: &Ctx,
    packs: &[Pack],
    read: &mut impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
    builtin: bool,
) -> Result<Checked, PackError> {
    // The repository's own test file globs make more files tests (contract §6, "Repository
    // test files").
    let packs = crate::test_data::TestData::of_run(ctx.top, ctx.run_dir).with_tests(packs);
    check_inner_mode(ctx, &packs, read, builtin, &Mode::On, false)
}

fn check_inner_mode(
    ctx: &Ctx,
    packs: &[Pack],
    read: &mut impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
    builtin: bool,
    mode: &Mode,
    skip_preflight: bool,
) -> Result<Checked, PackError> {
    crate::steps::trace_tree(ctx);
    // The snapshots of a mutation call share the reads that a full object id keys, also
    // when no request opened a scope. Inside a request this scope is the request's own.
    // Each mutant's command starts after a check boundary, so every other read is fresh.
    adlc_evidence::reuse_object_reads(|| {
        crate::steps::removing_check_outputs(ctx, || {
            mutation_check(ctx, packs, read, builtin, mode, skip_preflight)
        })
    })
}

/// The one-based lines that a test of the run base gained since build, when it only gained
/// lines (contract §6, "Mutation: tests in run-owned files"). `None` refuses the change.
///
/// `built.json` names only the files that differ from the run base. A file that it leaves
/// out was built as the run base holds it. For a file that it names, the old text is the
/// file in the checked tree, and its digest must match.
fn grown_base_test(
    ctx: &Ctx,
    built: &Value,
    base: &str,
    path: &str,
) -> Result<Option<BTreeSet<usize>>, PackError> {
    if test_record::no_symlink(ctx.top, path).is_err() {
        return Ok(None);
    }
    let entry = built["files"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|file| file["path"] == path);
    let (commit, digest) = match entry {
        None => (base, None),
        Some(file) => match (&ctx.built_tree, file["sha256"].as_str()) {
            (Some(tree), Some(digest)) => (tree.as_str(), Some(digest)),
            _ => return Ok(None),
        },
    };
    let out = changes::git(ctx.top, &["cat-file", "blob", &format!("{commit}:{path}")])?;
    if !out.status.success()
        || digest
            .is_some_and(|digest| adlc_evidence::lower_hex(&Sha256::digest(&out.stdout)) != digest)
    {
        return Ok(None);
    }
    let now = fs::read(ctx.top.join(path))
        .map_err(|e| error(format!("Cannot read the changed test `{path}`: {e}.")))?;
    Ok(test_record::added_lines(&out.stdout, &now))
}

/// The command that the mutants run, and the kept related selection that gave it.
pub(crate) struct Chosen {
    pub(crate) choice: scope_fallback::Choice,
    pub(crate) selection: Option<crate::related_selection::Reuse>,
    /// Why no kept selection applies, when the run selects related tests.
    pub(crate) selection_unavailable: Option<String>,
    /// The changed files that `test.ciOnlyPaths` left to CI. Mutation gives them no mutants.
    pub(crate) ci_only: Vec<String>,
}

/// Chooses the command of the mutants for the change snapshot `before`.
pub(crate) fn choose_command(
    ctx: &Ctx,
    packs: &[Pack],
    before: &Value,
) -> Result<Chosen, PackError> {
    let files = before["files"]
        .as_array()
        .expect("snapshot files")
        .iter()
        .map(|file| file["path"].as_str().expect("snapshot path").to_owned())
        .collect::<Vec<_>>();
    let missing = || error("Set test.command before running mutation.");
    let selected =
        config::select_mutation_test_command(ctx.top, config::At::Run(ctx.run_dir), &files)?
            .ok_or_else(missing)?;
    // Mutation runs one command. Several selected commands or a derived related-test
    // command run test.command instead; the result and the summary name a fallback.
    // With a kept related selection, mutation runs build's selection of this tree, or that
    // selection extended to the test files that changed since (contract §11.1, "One selection
    // per tree"). It never falls back to a broader command.
    let selection = match config::test_selection(ctx.top, config::At::Run(ctx.run_dir))? {
        config::TestSelection::Configured => None,
        setting => Some(
            crate::related_selection::reuse(ctx, before, false)
                .map_err(|why| crate::related_selection::unavailable(setting, why)),
        ),
    };
    // `test.broadTests: "ci"` lets rule 8 keep the scope commands for the covered files.
    let ci = if !selected.partial.is_empty() || selected.runs().len() > 1 {
        config::ci_checks(ctx.top, config::At::Run(ctx.run_dir))?.is_some()
    } else {
        false
    };
    let ci_only = selected.ci_only.clone();
    let mutable = scope_fallback::uncovered_code(ctx.top, packs, &files)
        .into_iter()
        .filter(|file| !ci_only.contains(file))
        .collect::<Vec<_>>();
    let choice = match &selection {
        Some(Ok(reuse)) => scope_fallback::Choice {
            command: command::chain(
                &reuse
                    .commands
                    .iter()
                    .map(|command| command.command.clone())
                    .collect::<Vec<_>>(),
            ),
            fallback: Value::Null,
            scopes: Vec::new(),
        },
        _ => scope_fallback::choose(selected, ci, || {
            config::test_command(ctx.top, config::At::Run(ctx.run_dir))?.ok_or_else(missing)
        })?,
    };
    let uncovered: Vec<String> = mutable
        .into_iter()
        .filter(|file| {
            !choice
                .scopes
                .iter()
                .any(|(_, paths)| adlc_paths::glob::any_match(paths, file))
        })
        .collect();
    // With `test.broadTests: "ci"`, CI runs the whole suite. So the selected scope commands
    // replace `test.command` as the selected command, and the classic baseline runs them
    // (contract §11, "Broad tests in CI"). When an uncovered code file exists, it keeps
    // `test.command` and only that file's mutants fall back to it.
    let choice = if !choice.scopes.is_empty() && ci && uncovered.is_empty() {
        let commands = choice
            .scopes
            .iter()
            .map(|(command, _)| command.clone())
            .collect::<Vec<_>>();
        scope_fallback::Choice {
            command: command::chain(&commands),
            ..choice
        }
    } else if !choice.scopes.is_empty() && ci {
        scope_fallback::Choice {
            fallback: json!({"reason":"uncovered","files":uncovered,"scoped":true}),
            ..choice
        }
    } else {
        choice
    };
    let selection_unavailable = match &selection {
        Some(Err(reason)) => Some(reason.clone()),
        _ => None,
    };
    Ok(Chosen {
        choice,
        selection: selection.and_then(Result::ok),
        selection_unavailable,
        ci_only,
    })
}

/// The mutants of the changed lines of `changed`, after each pack's selection, sorted by
/// file and place, with the files that mutation skips. `engine` loads the mutator of a pack.
/// An engine that does not load stops the generation with its pack and its failure.
pub(crate) fn generate<'p, E>(
    ctx: &Ctx,
    packs: &'p [Pack],
    changed: &mut changes::ChangeSnapshot,
    base: &str,
    ci_only: &[String],
    mut engine: impl FnMut(&'p Pack) -> Result<Mutator, E>,
) -> Result<Result<Generated, (&'p Pack, E)>, PackError> {
    let paths = changed.paths.clone();
    let marked = adlc_signals::generated_paths(ctx.top, base, &paths);
    let support = non_production_rules(ctx.top, base, &ctx.verification);
    let lines = lines_to_mutate(ctx, packs, changed, &paths, &marked, &support, ci_only)?;
    let mut generated = Generated::default();
    // A test file that code uses can hold code that no mutant checks.
    let tests: Vec<String> = paths
        .iter()
        .filter(|file| is_test(packs, file))
        .cloned()
        .collect();
    let used = crate::test_imports::used_by_code(ctx.top, &tests, |file| {
        !is_test(packs, file) && packs.iter().any(|pack| pack.owns(file))
    })?;
    generated.skipped.extend(paths.iter().filter_map(|file| {
        if let Some((_, by)) = used.iter().find(|(test, _)| test == file) {
            Some(crate::test_imports::skipped(file, by))
        } else if is_test(packs, file) {
            Some(skipped_test(file))
        } else if ci_only.iter().any(|path| path == file) {
            Some(json!({"file":file,"reason":"ci only"}))
        } else if marked.contains(file) {
            Some(json!({"file":file,"reason":"generated"}))
        } else if support.is_verification(file) {
            Some(json!({"file":file,"reason":"verification file"}))
        } else if adlc_signals::test_support(file) {
            Some(json!({"file":file,"reason":"test support"}))
        } else {
            None
        }
    }));
    // A pack that steps aside mutates nothing: its tools do not run in the repository
    // (contract §11.1, "Packs that step aside").
    let aside: Vec<&str> = packs
        .iter()
        .filter(|pack| crate::static_commands::set_aside(ctx.top, base, pack).is_some())
        .map(|pack| pack.id.as_str())
        .collect();
    if !aside.is_empty() {
        let listed: Vec<String> = generated
            .skipped
            .iter()
            .filter_map(|entry| entry["file"].as_str().map(str::to_owned))
            .collect();
        generated.skipped.extend(
            lines
                .keys()
                .filter(|file| !listed.contains(file))
                .filter(|file| {
                    packs
                        .iter()
                        .any(|pack| aside.contains(&pack.id.as_str()) && pack.owns(file))
                })
                .map(|file| json!({"file":file,"reason":"pack set aside"})),
        );
    }
    for pack in packs
        .iter()
        .filter(|pack| !aside.contains(&pack.id.as_str()))
    {
        let mut inputs = Vec::new();
        for (file, lines) in &lines {
            if let Some(input) = owned_input(ctx.top, pack, file, lines.clone())? {
                inputs.push(input);
            }
        }
        if inputs.is_empty() {
            continue;
        }
        let mut engine = match engine(pack) {
            Ok(engine) => engine,
            Err(failure) => return Ok(Err((pack, failure))),
        };
        let out = style_only::generate(pack, &mut engine, inputs)?;
        generated.mutants.extend(out.mutants);
        generated.skipped.extend(out.skipped);
        generated.unmatched.extend(out.unmatched);
        generated.code_lines.extend(out.code_lines);
    }
    generated
        .mutants
        .sort_by(|a, b| (&a.file, a.start, a.end).cmp(&(&b.file, b.start, b.end)));
    Ok(Ok(generated))
}

fn mutation_check(
    ctx: &Ctx,
    packs: &[Pack],
    read: &mut impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
    builtin: bool,
    mode: &Mode,
    skip_preflight: bool,
) -> Result<Checked, PackError> {
    let state = ctx.run_dir.join("mutation");
    let saved = skip_preflight
        .then(|| tool_error::SavedRecords::read(&state))
        .transpose()?;
    let keeps_list = std::cell::Cell::new(skip_preflight);
    let checked = mutation_checked(ctx, packs, read, builtin, &keeps_list, mode, saved.as_ref());
    if let Some(saved) = &saved {
        saved.unchanged(&state)?;
    }
    // A refusal must not show the explained survivors of an older call in status. A built-in
    // mutator that failed twice checked nothing, so that call leaves the list as it is.
    if checked.is_err() && !keeps_list.get() {
        save_explained(&ctx.run_dir.join("mutation"), &[])?;
    }
    checked
}

/// Drop saved snapshot entries of foldable run files that `done` took from the working tree:
/// direct files of this run's folder that are absent from the working tree and from `HEAD`.
fn drop_taken_run_files(ctx: &Ctx, built: &mut Value) -> Result<(), PackError> {
    let prefix = format!(".adlc/changes/{}/", ctx.folder);
    let Some(files) = built["files"].as_array_mut() else {
        return Ok(());
    };
    let mut kept = Vec::with_capacity(files.len());
    for file in files.drain(..) {
        let Some(path) = file["path"].as_str() else {
            kept.push(file);
            continue;
        };
        let foldable = path
            .strip_prefix(&prefix)
            .is_some_and(|name| !name.contains('/') && adlc_evidence::run_data::folds(name));
        if foldable {
            let absent = matches!(
                std::fs::symlink_metadata(ctx.top.join(path)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            );
            if absent && !changes::existed_at_base(ctx.top, "HEAD", path)? {
                continue;
            }
        }
        kept.push(file);
    }
    *files = kept;
    Ok(())
}

fn mutation_checked(
    ctx: &Ctx,
    packs: &[Pack],
    read: &mut impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
    builtin: bool,
    keeps_list: &std::cell::Cell<bool>,
    mode: &Mode,
    saved: Option<&tool_error::SavedRecords>,
) -> Result<Checked, PackError> {
    let started = adlc_base::clock::now();
    let state = ctx.run_dir.join("mutation");
    // A refusal before a result is available must not show an older call's
    // totals in status. A skip preflight preserves all earlier mutation records.
    if saved.is_none()
        && let Err(e) = fs::remove_file(state.join("totals.json"))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error(format!(
            "Cannot clear previous mutation totals: {e}."
        )));
    }
    // Test data of the base config may change here as tests may (contract §6).
    let data = crate::steps::test_data_at_run_base(ctx)?;
    let test_or_data = |file: &str| is_test(packs, file) || data.covers(file);
    test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    let ticket_path = ctx
        .top
        .join(format!(".adlc/changes/{}/ticket.json", ctx.folder));
    let ticket = adlc_ticket::ticket::load(&ticket_path, ctx.run).map_err(|_| {
        error("Cannot read the sealed ticket. Restore ticket.json before mutation.")
    })?;
    let skip = !ctx.tests_required && ticket["tests"]["required"] == false;
    // A pre-build skip has no static-check scope or checked tree to record.
    if skip && ctx.built_tree.is_none() && saved.is_none() {
        match fs::symlink_metadata(ctx.run_dir.join("built.json")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return skipped(ctx, started).map(Checked::Passed);
            }
            Err(e) => return Err(error(format!("Cannot inspect built.json: {e}."))),
            Ok(_) => {}
        }
    }
    // Recover before comparing snapshots: an interrupted mutant is not an agent edit.
    // A skip never follows a linked or non-file journal or backup.
    if saved.is_some() {
        for name in ["restore.json", "restore.bin"] {
            match fs::symlink_metadata(state.join(name)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Ok(metadata) if metadata.file_type().is_file() => {}
                Ok(_) => return Err(error(format!("Mutation {name} is not a regular file."))),
                Err(problem) => {
                    return Err(error(format!("Cannot inspect mutation {name}: {problem}.")));
                }
            }
        }
    }
    adlc_mutator::recover(ctx.top, &state).map_err(engine_error)?;
    // Worker copies are outside the builder's tree. An interrupted call can leave one, with
    // a mutant in it, and no later call reads it.
    parallel::clean(&state)
        .map_err(|e| error(format!("Cannot remove the mutant worker copies: {e}.")))?;
    // A switched copy whose run folder is gone has no run that removes it.
    switched_folder::sweep();
    // A kept folder whose checkout is gone has no run that removes it.
    crate::kept_folder::sweep();
    let mut built = changes::load_built_in(ctx.top, ctx.run_dir)?;
    let notes = format!(".adlc/changes/{}/mutation.json", ctx.folder);
    let base = changes::base(ctx.run_dir)?;
    let mut base_changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base)?;
    let before = base_changed.snapshot()?;
    // Only the paths count here: the freeze below takes the one digest of each test.
    let frozen = Record::paths_at_with_changed(ctx, Some(&base_changed.paths))?;
    // ADLC's record commit after the checked step is not a change of this step.
    let recorded = changes::reconcile_record_commits(ctx.top, ctx.folder, &base, &mut built)?;
    drop_taken_run_files(ctx, &mut built)?;
    let differences = changes::differ(&built, &before);
    let mut refused = Vec::new();
    // A test of the run base may only gain lines. Lint reads only the added lines.
    let mut grown = BTreeMap::new();
    for file in &differences {
        if file == &notes {
            continue;
        }
        if !test_or_data(file) || !ctx.top.join(file).is_file() {
            refused.push(file.as_str());
        } else if changes::existed_at_base(ctx.top, &base, file)? {
            match is_test(packs, file)
                .then(|| grown_base_test(ctx, &built, &base, file))
                .transpose()?
                .flatten()
            {
                Some(added) => {
                    grown.insert(file.clone(), added);
                }
                None => refused.push(file.as_str()),
            }
        }
    }
    if !refused.is_empty() {
        let mut named = refused
            .iter()
            .take(CODE_CHANGED_SHOWN)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        if refused.len() > CODE_CHANGED_SHOWN {
            named.push_str(&format!(" and {} more", refused.len() - CODE_CHANGED_SHOWN));
        }
        return Err(PackError::new(
            format!("Restore the implementation; in this step only tests that this run wrote, new test files, lines added to the tests of the run base and mutation.json may change. Changed since build: {named}."),
            "Restore the changed implementation files and each changed or removed line of the tests that existed at the run base, then add tests to new test files, to test files that this run wrote or as added lines in the tests of the run base, or explain each survivor in mutation.json.",
        ).with_cause("code-changed"));
    }
    let new_tests = differences
        .iter()
        .filter(|file| *file != &notes && is_test(packs, file))
        .cloned()
        .collect::<Vec<_>>();
    // With saved evidence, no worker or user command may run until it can be isolated from
    // that evidence. An unchanged test set needs no lint, and the static scope below must
    // also be empty. A refusal leaves the earlier files byte for byte.
    if saved.is_some_and(|saved| saved.any()) && !new_tests.is_empty() {
        return Err(PackError::new(
            "Saved mutation evidence cannot be protected while changed tests need lint.",
            "Keep the saved evidence and continue mutation normally, or rerun the checks in a new run.",
        ));
    }
    // A command that edits the tests it runs cannot prove them.
    let mut watched = frozen
        .into_iter()
        .filter(|path| ctx.top.join(path).is_file())
        .collect::<Vec<_>>();
    watched.extend(new_tests.iter().cloned());
    watched.sort();
    watched.dedup();
    let watched = test_record::freeze(ctx.top, &watched)?;
    lint_new_tests(ctx, packs, &new_tests, &grown, &before, &base)?;
    // The signed static-checks tree, not built.json, determines which files need checks.
    // Without a checked tree, the snapshot already read above serves the static checks.
    let mut static_tree_changed = match ctx.built_tree.as_deref() {
        Some(tree) => Some(changes::ChangeSnapshot::read_in(
            ctx.top,
            ctx.run_dir,
            tree,
        )?),
        None => None,
    };
    let static_paths = match &static_tree_changed {
        Some(changed) => changed
            .paths
            .iter()
            .filter(|path| *path != &notes && !recorded.contains(*path))
            .cloned()
            .collect::<Vec<_>>(),
        None => new_tests.clone(),
    };
    if saved.is_some_and(|saved| saved.any()) && !static_paths.is_empty() {
        return Err(PackError::new(
            "Saved mutation evidence cannot be protected while changed files need static checks.",
            "Keep the saved evidence and continue mutation normally, or rerun the checks in a new run.",
        ));
    }
    if !static_paths.is_empty() {
        let changed = static_tree_changed.as_mut().unwrap_or(&mut base_changed);
        let checked =
            crate::steps::mutation_static_checks(ctx, &watched, &base, changed, &static_paths);
        watched.unchanged(ctx.top, "mutation")?;
        if changes::snapshot(ctx.top, ctx.run_dir)? != before {
            return Err(error("The static checks changed files. Restore them and stop the checks from editing files.").with_cause("code-changed"));
        }
        checked?;
    }
    if let Some(saved) = saved {
        let intact = || -> Result<(), PackError> {
            watched.unchanged(ctx.top, "mutation")?;
            if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                return Err(error(
                    "Files changed during mutation preflight. Restore them before continuing.",
                )
                .with_cause("code-changed"));
            }
            if adlc_mutator::pending(ctx.top, &state)
                .map_err(engine_error)?
                .is_some()
            {
                return Err(error("A mutation restore journal remains after preflight."));
            }
            for name in ["restore.json", "restore.bin"] {
                match fs::symlink_metadata(state.join(name)) {
                    Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => return Err(error(format!("Mutation {name} remains after recovery."))),
                    Err(problem) => {
                        return Err(error(format!("Cannot inspect mutation {name}: {problem}.")));
                    }
                }
            }
            Ok(())
        };
        intact()?;
        saved.validate(ctx, &state)?;
        intact()?;
        return Ok(Checked::Passed(Value::Null));
    }
    if skip {
        return skipped(ctx, started).map(Checked::Passed);
    }
    if let Mode::Off { source } = mode {
        return Ok(Checked::Passed(preview::off(
            ctx,
            packs,
            read,
            &before,
            &base,
            source,
            started,
            &mut base_changed,
        )));
    }
    let runaway_minutes = config::mutation_runaway_minutes(ctx.top, ctx.run_dir)?;
    let Chosen {
        choice,
        selection,
        selection_unavailable,
        ci_only,
    } = choose_command(ctx, packs, &before)?;
    let command = choice.command.clone();
    // Reuse the integrity snapshot instead of repeating the Git setup and base
    // hashing before the baseline can start.
    let snapshot = without_notes(ctx, before.clone());
    let code_sha = carry::code_hash(ctx.top, &base, &snapshot, packs);
    // The ticket, the recovery, the lint, the static checks and the config passed above. From
    // here, a built-in mutator that cannot initialize is a tool error of ADLC.
    let held = tool_error::Held {
        state: &state,
        watched: &watched,
        before: &before,
        base: &base,
        ci_only: &ci_only,
        keeps_list,
    };
    let mut assets = Sha256::new();
    for pack in packs {
        // The manifest is part of the key only. No mutator reads it.
        assets.update(Sha256::digest(read(pack, "pack.json")?));
        for name in pack
            .rules
            .iter()
            .map(String::as_str)
            .chain(pack.grammars.iter().map(|g| g.wasm.as_str()))
        {
            let bytes = match tool_error::twice(builtin, ctx.deadline, || {
                read(pack, name).map_err(LoadFailure::asset)
            }) {
                Ok(bytes) => bytes,
                // The key needs every asset, so no key names the saved result here.
                Err(failure) => {
                    return tool_error::failed(ctx, packs, pack, failure, &held, None);
                }
            };
            assets.update(Sha256::digest(bytes));
        }
    }
    let assets = adlc_evidence::lower_hex(&assets.finalize());
    let mut hash = Sha256::new();
    for value in [
        snapshot.to_string(),
        code_sha.clone(),
        command.clone(),
        crate::binary_version().into(),
        assets.clone(),
    ] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    let key = format!("sha256:{}", adlc_evidence::lower_hex(&hash.finalize()));
    let cached = saved_result(&state)?;
    let reuse = resumes(cached.as_ref(), &key);
    let complete = reuse
        && cached.as_ref().is_some_and(|saved| {
            saved["mutants"].as_array().is_some_and(|mutants| {
                mutants
                    .iter()
                    .all(|m| m["outcome"] != "pending" && related::verified_kill(saved, m))
            })
        });
    let previous_ms = cached.as_ref().and_then(|v| v["ms"].as_u64()).unwrap_or(0);
    let elapsed_ms = || {
        previous_ms.saturating_add(
            u64::try_from(adlc_base::clock::since(started).as_millis()).unwrap_or(u64::MAX),
        )
    };
    let mut completed_before = 0;
    let mut attempted = 0;
    let mut baseline_cut = false;
    let (mut result, ran) = if complete {
        (cached.clone().unwrap(), Ok(()))
    } else {
        // The classic baseline of the key: saved by an earlier call, run now, or owed. A pack
        // with a switch form may decide every mutant on the switched build, so its baseline
        // waits until a classic verdict needs it.
        // A call of the key that stopped before it saved its result may have kept its passed
        // baseline.
        let saved_baseline = cached
            .as_ref()
            .filter(|_| reuse)
            .and_then(|saved| {
                Some(Baseline {
                    took: Duration::from_millis(saved["baselineMs"].as_u64()?),
                    passed: serde_json::from_value::<Vec<String>>(saved["passedTests"].clone())
                        .ok(),
                })
            })
            .or_else(|| passed_baseline::load(&state, &key));
        let may_switch = packs.iter().any(|pack| {
            pack.mutation
                .related
                .iter()
                .any(|form| form.switch.is_some())
        });
        watched.unchanged(ctx.top, "mutation")?;
        let mut changed = changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, &base)?;
        if changed.snapshot()? != before {
            return Err(error(
                "Files changed before mutant generation. Restore them, then call done again.",
            )
            .with_cause("code-changed"));
        }
        let generation_started = adlc_base::clock::now();
        let mut generated = match generate(ctx, packs, &mut changed, &base, &ci_only, |pack| {
            tool_error::twice(builtin, ctx.deadline, || {
                load_staged(pack, |name| read(pack, name))
            })
        })? {
            Ok(generated) => generated,
            Err((pack, failure)) => {
                return tool_error::failed(ctx, packs, pack, failure, &held, Some(&key));
            }
        };
        // The preview of a run with mutation on, so a later reader can compare it with the
        // result (contract §6, "Mutation: preview"). It never stops the check.
        preview::save_on(
            ctx,
            packs,
            &before,
            &base,
            preview::Selection {
                command: &command,
                kept: selection.as_ref(),
                unavailable: selection_unavailable.as_deref(),
                fallback: &choice.fallback,
            },
            &generated,
            generation_started,
        );
        let no_mutants = no_mutants_reason(&generated);
        // A new key may use the passing test run of the last build on the same tree, with the
        // same command (contract, "Mutation: the build's test run as the classic baseline").
        let from_build = (saved_baseline.is_none() && !generated.mutants.is_empty())
            .then(|| {
                build_baseline::load_command(
                    ctx.top,
                    ctx.run_dir,
                    &base,
                    &before,
                    &command,
                    stop_at(packs, &command),
                )
            })
            .flatten();
        // A resumed key keeps the source of the baseline that it saved.
        let classic_from_build = from_build.is_some()
            || (saved_baseline.is_some()
                && reuse
                && cached
                    .as_ref()
                    .is_some_and(|saved| saved["baselineFromBuild"] == true));
        let saved_baseline = saved_baseline.or(from_build);
        let mut classic = match saved_baseline {
            None if !may_switch && !generated.mutants.is_empty() => {
                guard_classic(ctx, &command)?;
                let baseline = run_classic(ctx, &command, packs, &watched, &before)?;
                // The result is saved only after the related baselines. Keep this one now,
                // so a call that stops before then does not run it again.
                passed_baseline::save(&state, &key, &baseline);
                Some(baseline)
            }
            saved => saved,
        };
        // A call of the same key reuses the baseline syntax check that passed under it: the key
        // holds every input of it (contract, "Mutation: the per-mutant limit and the cache").
        // A call with no time left still runs it, so it refuses before it saves anything.
        let syntax_saved = reuse
            && adlc_base::clock::now() < ctx.deadline
            && cached
                .as_ref()
                .is_some_and(|saved| saved["syntaxPassed"] == true);
        let mut syntax_passed = syntax_saved;
        // Whether the static checks covered the baseline syntax check of a pack in this call.
        let mut syntax_from_static = false;
        if !syntax_saved {
            let syntax_packs = packs
                .iter()
                .filter_map(|pack| {
                    let files = generated
                        .mutants
                        .iter()
                        .filter(|m| pack.owns(&m.file))
                        .map(|m| m.file.clone())
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>();
                    (!files.is_empty()).then_some((pack, files))
                })
                .collect::<Vec<_>>();
            // A pack whose covering static check passed on this tree needs no second check
            // (contract, "Mutation: the static checks as the baseline syntax check").
            let needed = syntax_packs.len();
            let syntax_packs = syntax_packs
                .into_iter()
                .filter(|(pack, _)| {
                    !syntax_covered::covers(ctx.top, ctx.run_dir, &base, &before, pack)
                })
                .collect::<Vec<_>>();
            syntax_from_static = syntax_packs.len() < needed;
            if syntax_packs.is_empty() {
                syntax_passed = needed > 0;
            } else {
                baseline_syntax(ctx.top, ctx.deadline, &syntax_packs)?;
                watched.unchanged(ctx.top, "mutation")?;
                if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                    return Err(error(
                        "The baseline syntaxCheck changed files. Restore them and stop the command from editing files.",
                    ).with_cause("code-changed"));
                }
                syntax_passed = true;
            }
        }
        let (carry, carry_kills) = if reuse {
            (cached.as_ref().unwrap()["carry"].clone(), None)
        } else {
            let previous = cached
                .as_ref()
                .filter(|saved| {
                    saved["binaryVersion"] == crate::binary_version()
                        && saved["testCommand"]
                            .as_str()
                            .is_some_and(|saved| incremental::same_tests(saved, &command))
                        && saved["packAssets"] == assets
                        && saved["carry"]["codeSha256"] == code_sha
                })
                .and_then(|saved| saved["carry"]["tests"].as_object());
            match carry::tests(ctx, packs, &before, previous) {
                Ok((tests, edited)) => {
                    let mut carry = json!({"codeSha256":code_sha,"tests":tests});
                    if let Some(edited) = edited.as_ref().filter(|edited| !edited.is_empty()) {
                        carry["edited"] = json!(edited);
                    }
                    (carry, edited)
                }
                Err(reason) => (json!({"refused": reason}), None),
            }
        };
        let edited = carry_kills.clone().unwrap_or_default();
        let carry_kills = carry_kills.is_some();
        if reuse || carry_kills {
            let saved = cached.as_ref().unwrap();
            let old = saved["mutants"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|mutant| related::verified_kill(saved, mutant))
                .filter_map(|mutant| Some((mutant["id"].as_str()?, mutant)))
                .collect::<BTreeMap<_, _>>();
            for mutant in &mut generated.mutants {
                if let Some(old) = old.get(mutant.id.as_str())
                    && (reuse
                        || (carry::carries(ctx.top, old, &edited)
                            && old["file"] == mutant.file
                            && old["original"] == mutant.original
                            && old["replacement"] == mutant.replacement))
                {
                    reuse_outcome(mutant, old)?;
                    mutant.carried |= carry_kills;
                }
            }
        }
        if reuse {
            // A resumed call keeps the match and recheck plan saved under this key, also for a
            // mutant whose saved outcome it cannot reuse.
            let saved = cached.as_ref().unwrap()["mutants"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|mutant| Some((mutant["id"].as_str()?, mutant)))
                .collect::<BTreeMap<_, _>>();
            for mutant in &mut generated.mutants {
                if let Some(old) = saved.get(mutant.id.as_str()) {
                    mutant.matched = old["matched"] == true;
                    mutant.recheck = serde_json::from_value(old["recheck"].clone()).ok();
                    mutant.recheck_test = serde_json::from_value(old["recheckTest"].clone()).ok();
                }
            }
        }
        // Hints come only from the saved result of an earlier key with the same base, test
        // command, binary and pack assets. Anything else runs every mutant in full.
        if !reuse
            && let Some(earlier) = cached
                .as_ref()
                .filter(|saved| incremental::usable(saved, &base, &command, &assets))
        {
            incremental::plan(earlier, &mut generated.mutants);
        }
        completed_before = generated
            .mutants
            .iter()
            .filter(|m| m.outcome != "pending")
            .count();
        let mut related_baselines = cached
            .as_ref()
            .filter(|_| reuse)
            .and_then(|v| v["relatedBaselines"].as_object())
            .cloned()
            .unwrap_or_default();
        let verify_related = || {
            watched.unchanged(ctx.top, "mutation")?;
            if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                return Err(error(
                    "The related baseline test command changed files. Restore them and stop the command from editing files.",
                ).with_cause("code-changed"));
            }
            Ok(())
        };
        let (mut prepared, mut related_unavailable) = related::prepare_plans(
            ctx.top,
            Some(&base),
            packs,
            &command,
            &generated.mutants,
            ctx.deadline,
            related::Baselines {
                key: &key,
                records: &mut related_baselines,
            },
            verify_related,
        )?;
        // A part of a kept related selection that a build form made gives each of its files
        // the related plan of the configured command it came from (contract, "Mutation:
        // related tests", "A kept command of a build form").
        if let Some(kept) = &selection {
            let files = before["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|file| file["path"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            let candidates = kept_related::candidates(ctx, &files)?;
            let mut sources: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for mutant in generated.mutants.iter().filter(|m| m.outcome == "pending") {
                if prepared.related.contains_key(&mutant.file) {
                    continue;
                }
                if let Some(source) = kept.commands.iter().find_map(|part| {
                    kept_related::source(
                        ctx.top,
                        &base,
                        packs,
                        &part.command,
                        &candidates,
                        &mutant.file,
                    )
                }) {
                    sources.entry(source).or_default().insert(&mutant.file);
                }
            }
            for (source, files) in sources {
                let mutants = generated
                    .mutants
                    .iter()
                    .filter(|m| files.contains(m.file.as_str()))
                    .cloned()
                    .collect::<Vec<_>>();
                let (mut found, _) = related::prepare_plans(
                    ctx.top,
                    Some(&base),
                    packs,
                    source,
                    &mutants,
                    ctx.deadline,
                    related::Baselines {
                        key: &key,
                        records: &mut related_baselines,
                    },
                    verify_related,
                )?;
                // Only a file whose related baseline passed leaves the kept command.
                for (file, related) in found.related {
                    if let Some(plan) = found.plans.remove(&file) {
                        if let Some(coverage) = found.coverage.remove(&file) {
                            prepared.coverage.insert(file.clone(), coverage);
                        }
                        if let Some(switch) = found.switch.remove(&file) {
                            prepared.switch.insert(file.clone(), switch);
                        }
                        prepared.plans.insert(file.clone(), plan);
                        prepared.related.insert(file, related);
                        related_unavailable = None;
                    }
                }
            }
        }
        // A kept related selection matches no related form. Its parts can still give the
        // files of their package a switched build (contract, "Mutation: switched build").
        if selection.is_some() {
            kept_switch::add(&mut prepared, ctx.top, packs, &command, &generated.mutants);
        }
        // Each file of a selected scope runs that scope's command, after its one baseline.
        let already_related: BTreeSet<_> = prepared.related.keys().cloned().collect();
        let fallback = scope_fallback::prepare(
            &choice,
            &generated.mutants,
            scope_fallback::Prepare {
                top: ctx.top,
                packs,
                key: &key,
                deadline: ctx.deadline,
                records: &mut related_baselines,
                related: &mut prepared.related,
            },
            verify_related,
        )?;
        scope_fallback::notice(&command, &fallback);
        // A passing scope command can itself have a related form. Keep the scope command
        // when that form cannot be planned or its baseline does not pass.
        for (scope, _) in &choice.scopes {
            let scoped = generated
                .mutants
                .iter()
                .filter(|m| {
                    !already_related.contains(&m.file)
                        && prepared.related.get(&m.file) == Some(scope)
                })
                .cloned()
                .collect::<Vec<_>>();
            if scoped.is_empty() {
                continue;
            }
            let (mut scoped, _) = related::prepare_plans(
                ctx.top,
                Some(&base),
                packs,
                scope,
                &scoped,
                ctx.deadline,
                related::Baselines {
                    key: &key,
                    records: &mut related_baselines,
                },
                verify_related,
            )?;
            for (file, related) in scoped.related {
                if let Some(plan) = scoped.plans.remove(&file) {
                    prepared.coverage.remove(&file);
                    prepared.switch.remove(&file);
                    prepared.kept.remove(&file);
                    if let Some(coverage) = scoped.coverage.remove(&file) {
                        prepared.coverage.insert(file.clone(), coverage);
                    }
                    if let Some(switch) = scoped.switch.remove(&file) {
                        prepared.switch.insert(file.clone(), switch);
                    }
                    prepared.plans.insert(file.clone(), plan);
                    prepared.related.insert(file, related);
                    related_unavailable = None;
                }
            }
        }
        let mut recheck_baselines = cached
            .as_ref()
            .filter(|_| reuse)
            .and_then(|v| v["recheckBaselines"].as_object())
            .cloned()
            .unwrap_or_default();
        let verify_recheck = || {
            watched.unchanged(ctx.top, "mutation")?;
            if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                return Err(error(
                    "The recheck baseline test command changed files. Restore them and stop the command from editing files.",
                ).with_cause("code-changed"));
            }
            Ok(())
        };
        let mut rechecks = incremental::prepare(
            ctx.top,
            &prepared,
            &generated.mutants,
            ctx.deadline,
            &key,
            &related_baselines,
            &mut recheck_baselines,
            verify_recheck,
        )?;
        // An earlier kill or timeout with a named killing test first runs only that test.
        incremental::prepare_tests(
            ctx.top,
            packs,
            &command,
            &prepared,
            &generated.mutants,
            ctx.deadline,
            &key,
            &mut recheck_baselines,
            &mut rechecks,
            verify_recheck,
        )?;
        let mut coverage = cached
            .as_ref()
            .filter(|_| reuse)
            .and_then(|v| v["coverage"].as_object())
            .cloned()
            .unwrap_or_default();
        if !reuse {
            keep_previous(&state, cached.as_ref())?;
        }
        // A call with no pending mutant keeps the reason of the call that planned them.
        let related_unavailable = if generated.mutants.iter().any(|m| m.outcome == "pending") {
            related_unavailable.map(Value::from)
        } else {
            cached
                .as_ref()
                .filter(|_| reuse)
                .map(|saved| saved["relatedUnavailable"].clone())
                .filter(Value::is_string)
        };
        let mut switched_record = switched::load_record(&state, &key);
        let was_unavailable = switched_record["status"] == "unavailable";
        // A call whose classic baseline the budget cut keeps that need for the next call.
        let classic_needed = reuse
            && cached
                .as_ref()
                .is_some_and(|saved| saved["classicNeeded"] == true);
        // The checks of the run's own spec that run first on the classic path.
        let checks_first = checks_first(ctx, &command);
        // The wall time that the runaway pause allows this key, from an earlier call.
        let runaway_allowed = cached
            .as_ref()
            .filter(|_| reuse)
            .and_then(|saved| saved["runawayAllowedMs"].as_u64());
        // Finished mutant timings from earlier keys of the run, so a new key estimates from
        // measured mutant times rather than the baseline upper bound.
        let prior_finished = prior_finished_from(cached.as_ref(), reuse);
        let mut value = json!({
            "schema":"adlc.mutation-result/1","key":key,"base":base,"binaryVersion":crate::binary_version(),
            "baselineMs":classic.as_ref().map(|b| b.took.as_millis()),
            "passedTests":classic.as_ref().map(|b| b.passed.clone()),
            "testCommand":command,"testCommandFallback":fallback,"relatedBaselines":related_baselines,
            "recheckBaselines":recheck_baselines,"coverage":coverage,"switched":switched_record,
            "packAssets":assets,"carry":carry,"ms":previous_ms,"mutants":generated.mutants,
            "skipped":generated.skipped,"unmatched":generated.unmatched,
            "noMutantLines":no_mutants.as_ref().map(|_| &generated.code_lines),"noMutants":no_mutants,
            "relatedUnavailable":related_unavailable,"classicNeeded":classic_needed,
            "runawayAllowedMs":runaway_allowed,"priorFinished":prior_finished.map(|(count, ms)| json!({"count":count,"ms":ms})),
            "checksFirst":checks_first,
            "syntaxPassed":syntax_passed,"syntaxFromStaticChecks":syntax_from_static,"baselineFromBuild":classic_from_build,
            "selection":selection.as_ref().map(|reuse| json!({
                "selectedAt":reuse.tree,"source":reuse.source,"selection":reuse.how(),
                "extended":reuse.extended,"commands":crate::related_selection::commands_json(&reuse.commands),
                "binaryChanged":reuse.binary_changed_json(),
            })),
            "selectionUnavailable":selection_unavailable
        });
        // The baseline is saved before the stages of the switched build, so a call that the
        // time cuts in a stage does not run the baseline again.
        adlc_mutator::save(&state, &value).map_err(engine_error)?;
        let (switched_dir, _switched_lease) = if switched::has_switch(&prepared, &generated.mutants)
        {
            switched::copy_dir(ctx.top, &state)
        } else {
            (state.join("switched"), None)
        };
        let kept = _switched_lease.is_some();
        let kept_fresh = _switched_lease.as_ref().is_some_and(|lease| lease.fresh);
        let stages = {
            let mut engines = BTreeMap::<String, Mutator>::new();
            let mut render = |file: &str,
                              source: &[u8],
                              mutants: &[(usize, &Mutant)],
                              vars: &adlc_mutator::SwitchVars|
             -> Result<adlc_mutator::Switched, PackError> {
                let pack = packs
                    .iter()
                    .find(|pack| pack.owns(file))
                    .ok_or_else(|| error(format!("No pack owns mutant `{file}`.")))?;
                if !engines.contains_key(&pack.id) {
                    engines.insert(pack.id.clone(), load(pack, |name| read(pack, name))?);
                }
                engines
                    .get_mut(&pack.id)
                    .expect("loaded engine")
                    .switched(file, source, mutants, vars)
                    .map_err(engine_error)
            };
            switched::prepare(
                &switched::Prepare {
                    top: ctx.top,
                    state: &state,
                    dir: &switched_dir,
                    kept,
                    kept_fresh,
                    key: &key,
                    deadline: ctx.deadline,
                    selected: &command,
                    packs,
                    reuse_only: false,
                    cap: Some(crate::steps::step_budget(ctx.top, ctx.run_dir)),
                },
                &prepared,
                &generated.mutants,
                &mut switched_record,
                &mut render,
            )?
        };
        value["switched"] = switched_record.clone();
        if let switched::Stages::Cut { stage, advanced } = stages {
            // The time of the stages counts toward the wall time of the key.
            value["ms"] = json!(elapsed_ms());
            adlc_mutator::save(&state, &value).map_err(engine_error)?;
            crate::trace::cause("mutants-pending");
            let mut error = PackError::new(
                format!(
                    "The step budget ran out during {stage}, a stage of the switched build of the mutants. ADLC saved the stage. No mutant ran in this call."
                ),
                "Call done to continue. The next call goes on from the saved stage.",
            );
            // A call that saved a finished stage made progress, also on the first call of a
            // key, so the stage limit falls back to the classic baseline before the tries run
            // out (contract §6, "Mutation: progress and tries").
            if advanced {
                error.kind = crate::ErrorKind::Progressed;
            }
            return Err(error);
        }
        let build = switched::Build::new(
            &switched_dir,
            &prepared,
            &command,
            &generated.mutants,
            &key,
            &switched_record,
        );
        // The classic baseline runs now unless the switched build can decide every mutant
        // that this key still needs to decide.
        if !generated.mutants.is_empty()
            && classic.is_none()
            && (classic_needed || !switched_decides_all(build.as_ref(), &generated.mutants))
        {
            // In the call where the switched build gave up at its stage limit, the classic
            // baseline that replaces it is progress even when the budget cuts it.
            let fell_back = !was_unavailable && switched_record["status"] == "unavailable";
            guard_classic(ctx, &command)?;
            let baseline =
                run_classic(ctx, &command, packs, &watched, &before).map_err(|mut error| {
                    if fell_back && error.cause == Some("budget-exhausted") {
                        error.message = format!(
                            "The switched build of the mutants did not finish its stages. Thus mutation uses the classic baseline. The step budget ran out before that baseline finished. No mutant ran in this call. {}",
                            error.message
                        );
                        error.next = "Call done to continue. The next call runs the classic baseline with the whole step budget.".into();
                        error.kind = crate::ErrorKind::Progressed;
                    }
                    error
                })?;
            value["baselineMs"] = json!(baseline.took.as_millis());
            value["passedTests"] = json!(baseline.passed);
            value["classicNeeded"] = json!(false);
            adlc_mutator::save(&state, &value).map_err(engine_error)?;
            classic = Some(baseline);
        }
        // Until the classic baseline runs, the mutants get a provisional limit from the
        // baseline on the switched copy. Only the switched build decides with it.
        let switched_baseline = switched::baseline_ms(&switched_record);
        value["switchedBaselineMs"] = json!(switched_baseline);
        let limit = match &classic {
            Some(baseline) => timeout(baseline.took),
            None => timeout(Duration::from_millis(switched_baseline.unwrap_or(0))),
        };
        let passed_tests = passed_tests(
            &command,
            classic.as_ref().and_then(|b| b.passed.as_deref()),
            &key,
            &related_baselines,
        );
        // The switched build stands in for the coverage measurement of the mutants that it
        // holds. The others keep that measurement.
        let unswitched = generated
            .mutants
            .iter()
            .filter(|mutant| {
                build
                    .as_ref()
                    .is_none_or(|build| !build.plans.contains_key(&mutant.id))
            })
            .cloned()
            .collect::<Vec<_>>();
        coverage::measure(
            &coverage::Measure {
                top: ctx.top,
                dir: &state.join("coverage"),
                key: &key,
                deadline: ctx.deadline,
                selected: &command,
                baselines: classic
                    .iter()
                    .map(|baseline| {
                        (
                            command.clone(),
                            u64::try_from(baseline.took.as_millis()).unwrap_or(u64::MAX),
                        )
                    })
                    .chain(related_baselines.iter().filter_map(|(command, record)| {
                        Some((command.clone(), record["baselineMs"].as_u64()?))
                    }))
                    .collect(),
                min_estimate: coverage::MIN_ESTIMATE,
            },
            &prepared,
            &unswitched,
            &mut coverage,
            || {
                watched.unchanged(ctx.top, "mutation")?;
                if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                    return Err(error(
                        "The coverage test commands changed files. Restore them and stop the commands from editing files. A test that starts a program without its environment can leave a raw profile file in the checkout: remove that file and let the program keep the environment.",
                    ).with_cause("code-changed"));
                }
                Ok(())
            },
        )?;
        let subsets = coverage::subsets(&prepared, &command, &unswitched, &key, &coverage);
        value["coverage"] = json!(coverage);
        adlc_mutator::save(&state, &value).map_err(engine_error)?;
        // The runaway pause: the first call that reaches the mutants checks the estimate, and
        // each later call the wall time of the key (contract, "Mutation: runaway pause").
        if generated.mutants.iter().any(|m| m.outcome == "pending") {
            let budget = crate::steps::step_budget(ctx.top, ctx.run_dir);
            let estimate_ms = generated
                .mutants
                .iter()
                .filter(|mutant| mutant.outcome == "pending")
                .map(|mutant| {
                    prepared
                        .related
                        .get(&mutant.file)
                        .and_then(|command| related_baselines[command]["baselineMs"].as_u64())
                        .unwrap_or(baseline_of(&value).0)
                })
                .fold(0u64, u64::saturating_add);
            carry::record_identities(ctx.top, &mut generated.mutants);
            value["mutants"] = serde_json::to_value(&generated.mutants).expect("mutants JSON");
            let runaway = Runaway {
                limit_ms: runaway_minutes.map_or_else(
                    || 2 * u64::try_from(budget.as_millis()).unwrap_or(u64::MAX / 2),
                    |minutes| minutes.saturating_mul(MS_PER_MINUTE),
                ),
                allowed_ms: value["runawayAllowedMs"].as_u64(),
                spent_ms: elapsed_ms(),
                estimate_ms,
                owner: Owner::read(&state),
            };
            let paused = runaway.check(&mut value, budget);
            value["ms"] = json!(elapsed_ms());
            adlc_mutator::save(&state, &value).map_err(engine_error)?;
            if let Some((paused, pause_estimate_ms)) = paused {
                // Every table keeps source and restoration guards. Only a signal-driven skip
                // needs the additional saved-result and explanation validation.
                keeps_list.set(true);
                let saved = VALIDATE_RUNAWAY
                    .with(std::cell::Cell::get)
                    .then(|| tool_error::SavedRecords::read(&state))
                    .transpose()?;
                watched.unchanged(ctx.top, "mutation")?;
                if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                    return Err(error(
                        "Files changed before mutation paused. Restore them before continuing.",
                    )
                    .with_cause("code-changed"));
                }
                if let Some(saved) = &saved {
                    saved.validate(ctx, &state)?;
                }
                watched.unchanged(ctx.top, "mutation")?;
                if changes::snapshot(ctx.top, ctx.run_dir)? != before {
                    return Err(error("Files changed while the mutation pause was checked. Restore them before continuing.")
                        .with_cause("code-changed"));
                }
                for name in ["restore.json", "restore.bin"] {
                    match fs::symlink_metadata(state.join(name)) {
                        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => {}
                        Ok(_) => {
                            return Err(error(format!("Mutation {name} remains at the pause.")));
                        }
                        Err(problem) => {
                            return Err(error(format!(
                                "Cannot inspect mutation {name}: {problem}."
                            )));
                        }
                    }
                }
                if let Some(saved) = &saved {
                    saved.unchanged(&state)?;
                }
                save_pause(&state, pause_estimate_ms)?;
                return Err(paused);
            }
        }
        let recorded_before = generated
            .mutants
            .iter()
            .filter(|m| m.command.is_some())
            .count();
        let workers = parallel::workers_at_base(ctx.top, &base)?;
        // The mutants of a switched build never run in worker copies. Workers of the
        // switched build share its copy instead.
        let sequential = rechecks
            .keys()
            .chain(subsets.keys())
            .chain(build.iter().flat_map(|build| build.plans.keys()))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let progress = |mutants: &[adlc_mutator::Mutant]| {
            crate::command::running::mutants(
                mutants.iter().filter(|m| m.outcome != "pending").count(),
                mutants.len(),
            );
        };
        progress(&generated.mutants);
        // Worker copies run mutants the classic way, so they wait for the classic baseline.
        let decided = if workers > 1 && classic.is_some() {
            let paths = parallel::source_paths(ctx.top).unwrap_or_default();
            parallel::run(
                &parallel::Batch {
                    top: ctx.top,
                    state: &state,
                    logs: &ctx.run_dir.join("output/mutation"),
                    command: &command,
                    related: &prepared.related,
                    passed_tests: &passed_tests,
                    packs,
                    deadline: ctx.deadline,
                    timeout: limit,
                    workers,
                    paths: &paths,
                    sequential: &sequential,
                    #[cfg(test)]
                    crash: None,
                },
                &mut generated.mutants,
            )?
        } else {
            0
        };
        let decided = decided
            + match &build {
                Some(build) if workers > 1 => switched_workers::run(
                    &switched_workers::Batch {
                        top: ctx.top,
                        state: &state,
                        logs: &ctx.run_dir.join("output/mutation"),
                        command: &command,
                        related: &prepared.related,
                        packs,
                        deadline: ctx.deadline,
                        timeout: limit,
                        workers,
                        cores: config::cores(),
                    },
                    build,
                    &mut generated.mutants,
                )?,
                _ => 0,
            };
        // The classic baseline that the loop owes before its first classic mutant. It saves
        // the baseline under the key before any classic verdict.
        let owed = classic.is_none().then(|| {
            let (command, watched, before, state) = (&command, &watched, &before, &state);
            Box::new(move || {
                let baseline = match run_classic(ctx, command, packs, watched, before) {
                    Err(cut) if cut.cause == Some("budget-exhausted") => return Ok(None),
                    ran => ran?,
                };
                let mut saved = fs::read(state.join("result.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .ok_or_else(|| error("Cannot read the saved mutation result."))?;
                saved["baselineMs"] = json!(baseline.took.as_millis());
                saved["passedTests"] = json!(baseline.passed);
                adlc_mutator::save(state, &saved).map_err(engine_error)?;
                Ok(Some(baseline))
            }) as OwedBaseline<'_>
        });
        let switch_files = prepared.switch.keys().cloned().collect::<BTreeSet<_>>();
        let no_switch_files = prepared.no_switch_files.clone();
        let mut runner = CommandRunner {
            top: ctx.top,
            command: &command,
            switched: build,
            passed_tests,
            related: prepared.related,
            packs,
            log: Some(ctx.run_dir.join("output/mutation/test.log")),
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: incremental::Rechecks {
                by_id: rechecks,
                limit,
                deadline: Some(ctx.deadline),
                subsets,
                checks_first: checks_first.clone(),
                ..Default::default()
            },
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic {
                run: owed,
                ..Classic::default()
            },
        };
        // After the workers decided mutants, the sequential loop starts only a mutant that
        // the time left can finish, as within one loop.
        progress(&generated.mutants);
        let ran =
            if decided == 0 || parallel::time_for_next(&generated.mutants, &runner, ctx.deadline) {
                let total = generated.mutants.len();
                let mut completed = generated
                    .mutants
                    .iter()
                    .filter(|m| m.outcome != "pending")
                    .count();
                adlc_mutator::run_reporting(
                    ctx.top,
                    &state,
                    &mut generated.mutants,
                    ctx.deadline,
                    limit,
                    &mut runner,
                    &mut |mutant| {
                        completed += 1;
                        crate::command::running::mutants(completed, total);
                        report_survivor(mutant);
                    },
                )
            } else {
                Ok(())
            };
        // The baseline that the loop ran is in result.json. The saved result keeps it, and a
        // cut baseline stays owed to the next call.
        if let Some(baseline) = &runner.classic.ran {
            value["baselineMs"] = json!(baseline.took.as_millis());
            value["passedTests"] = json!(baseline.passed);
        }
        baseline_cut = runner.classic.cut;
        if baseline_cut {
            value["classicNeeded"] = json!(true);
        }
        let ran = ran.map_err(|error| runner.into_pack_error(error));
        attempted = generated
            .mutants
            .iter()
            .filter(|m| m.command.is_some())
            .count()
            - recorded_before;
        let mut result = value;
        carry::record_identities(ctx.top, &mut generated.mutants);
        assign_classic_reasons(
            &mut generated.mutants,
            &switch_files,
            &no_switch_files,
            &result["switched"],
        );
        result["mutants"] = serde_json::to_value(generated.mutants).expect("mutants JSON");
        result["classicReasons"] = classic_reason_counts(
            result["mutants"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
        );
        (result, ran)
    };
    result["ms"] = json!(elapsed_ms());
    result["classicReasons"] = classic_reason_counts(
        result["mutants"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    );
    if ci_only.is_empty() {
        if let Some(object) = result.as_object_mut() {
            object.remove("ciOnly");
        }
    } else {
        result["ciOnly"] = json!(ci_only);
    }
    adlc_mutator::save(&state, &result).map_err(engine_error)?;
    telemetry::record(
        ctx,
        &state,
        &result,
        attempted,
        adlc_base::clock::since(started),
    );
    ran?;
    let budget = crate::steps::step_budget(ctx.top, ctx.run_dir);
    if baseline_cut {
        lazy_cut(&result, completed_before, budget)?;
    }
    stall_after_mutants();
    if post_mutant_reserve_spent(ctx) {
        // A pending mutant keeps its own progress or no-progress reply.
        pending_result(&result, reuse, completed_before, budget)?;
        return Err(post_mutant_cut(attempted > 0));
    }
    watched.unchanged(ctx.top, "mutation")?;
    if changes::snapshot(ctx.top, ctx.run_dir)? != before {
        return Err(error(
            "The test command changed files while running mutants. Restore them and stop it from editing files.",
        ).with_cause("code-changed"));
    }
    let totals = report(&result, attempted);
    save_totals(&state, &totals)?;
    pending_result(&result, reuse, completed_before, budget)?;
    // No mutant is pending, so nothing needs the measured build again.
    let _ = fs::remove_dir_all(state.join("coverage"));
    let mutants = result["mutants"].as_array().expect("checked mutants");
    let survivors = unexplained(ctx, &result)?;
    if !survivors.is_empty() {
        let mut message = survivors
            .iter()
            .take(20)
            .map(|m| {
                let text = |key: &str| m[key].as_str().unwrap_or("");
                survivor_entry(text("id"), text("original"), text("replacement"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        if survivors.len() > 20 {
            message.push_str(&format!(
                "\nand {} more, in {}",
                survivors.len() - 20,
                state.join("result.json").display()
            ));
        }
        for (id, reason) in explanations(ctx)? {
            if !valid_reason(&reason) && survivors.iter().any(|m| m["id"] == id) {
                message.push_str(&format!("\nRejected explanation for `{id}`: reason must be non-blank and at most 2000 characters."));
            }
        }
        return Err(PackError::new(
            format!("Surviving mutants need tests or explanations:\n{message}"),
            format!(
                "Dispatch the builder to add tests that kill the survivors, or write a reason for each in mutation.json. Add the tests in new test files, or after or between the lines of a test file, as the input suggests. Use {NOTES_EXAMPLE} with {{mutant, reason}} entries. Reasons must be non-blank and at most 2000 characters. Then call done again."
            ),
        ).with_cause("mutants-survived"));
    }
    let explained = explained(&explanations(ctx)?, &result);
    explained_within_cap(&explained)?;
    let count = |outcome: &str| mutants.iter().filter(|m| m["outcome"] == outcome).count();
    let ignored = explanations(ctx)?
        .into_iter()
        .filter(|(id, _)| {
            !mutants
                .iter()
                .any(|m| m["id"] == *id && m["outcome"] == "survived")
        })
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    let used_tests = crate::test_imports::not_run_reason(&result);
    let nothing_to_mutate = nothing_to_mutate(&result);
    let not_run = ordinary_not_run(&result);
    let verdict = if used_tests.is_some() {
        "Mutation not run: code uses a changed test file."
    } else if nothing_to_mutate.is_some() {
        "Mutation passed: nothing to mutate on changed lines."
    } else {
        "Mutation passed:"
    };
    summary(
        ctx,
        &format!(
            "{verdict} {} selected, {} run, {} carried over, {} cached, {} rechecked, {} new, {} ms total. {} killed, {} survived (explained), {} invalid, {} unviable, {} timeout. Unmatched: {}. Skipped files by reason: {}. Skipped: {}.{}",
            totals["selected"],
            totals["run"],
            totals["carriedOver"],
            totals["cached"],
            totals["rechecked"],
            totals["new"],
            totals["ms"],
            count("killed"),
            count("survived"),
            count("invalid"),
            count("unviable"),
            count("timeout"),
            result["unmatched"],
            totals["skipped"],
            result["skipped"],
            if ignored.is_empty() {
                String::new()
            } else {
                format!(" Ignored explanations: {}.", ignored.join(", "))
            } + &scope_fallback::summary(&result)
                + &checks_summary(&result)
                + &telemetry::phase_summary(&result)
                + &coverage::summary(&result)
                + &switched::summary(&result)
                + &classic_summary(&result)
                + &related::summary(&result)
        ),
    )?;
    // The run record names the commands that mutation ran and why (contract §7.2).
    if result["selection"].is_object() {
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .map_err(|e| PackError::new(e.message, e.next))?
            .git_tree;
        let mut record = result["selection"].clone();
        record["schema"] = json!("adlc.step-tests/1");
        record["step"] = json!("mutation");
        record["tree"] = json!(tree);
        record["baseline"] = json!(if result["baselineFromBuild"] == true {
            "build"
        } else if result["baselineMs"].is_u64() {
            "ran"
        } else {
            "not run"
        });
        record["broadTests"] = json!("ci");
        crate::steps::remember_step_tests(ctx.run_dir, "mutation", record);
    }
    changes::save_built(ctx.run_dir, &before)?;
    save_explained(&state, &explained)?;
    // The step passed. Until then, a call with new tests builds on the switched build.
    // A kept folder keeps its source copy and build; the switch folders of the run go.
    let _ = fs::remove_dir_all(switched::work_dir(&state));
    switched_folder::remove(ctx.run_dir);
    let mut totals = totals;
    if let Some(notice) = nothing_to_mutate {
        totals["nothingToMutate"] = json!(notice);
        save_totals(&state, &totals)?;
    }
    let mut totals = checked_totals(totals, ctx);
    if let Some(reason) = not_run {
        totals["notRun"] = json!(reason);
    }
    if !explained.is_empty() {
        totals["explained"] = json!(explained);
    }
    Ok(Checked::Passed(totals))
}

/// The saved result of the run's mutation folder `state`, when one exists.
fn saved_result(state: &Path) -> Result<Option<Value>, PackError> {
    match fs::read(state.join("result.json")) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|e| error(format!("Invalid mutation result: {e}.")))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(e.to_string())),
    }
}

/// The reason that `result` has no mutant on changed code, when no code uses a changed
/// test file.
fn no_mutants(result: &Value) -> Option<&str> {
    result["noMutants"].as_str().filter(|_| {
        result["mutants"].as_array().is_some_and(Vec::is_empty)
            && crate::test_imports::not_run_reason(result).is_none()
    })
}

/// The notice for changed code that no rule can mutate (contract §6,
/// "Mutation: changed code without mutants"). Older results may have no line record.
fn nothing_to_mutate(result: &Value) -> Option<String> {
    no_mutants(result).map(|_| {
        nothing_to_mutate_notice(&result["noMutantLines"]).unwrap_or_else(|| {
            "Mutation testing had nothing to test in these changes, so the run goes on.".into()
        })
    })
}

/// The reason that the finished `result` is not-run when code uses a changed test file.
fn ordinary_not_run(result: &Value) -> Option<String> {
    crate::test_imports::not_run_reason(result)
}

/// The most paths that a `code-changed` refusal of `mutation` names.
const CODE_CHANGED_SHOWN: usize = 20;

/// The part of the step summary about the run's checks first. Empty when no check ran first.
fn checks_summary(result: &Value) -> String {
    let Some(checks) = result["checksFirst"]
        .as_array()
        .filter(|checks| !checks.is_empty())
    else {
        return String::new();
    };
    let killed = result["mutants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|mutant| mutant["tests"] == "checks" && mutant["outcome"] == "killed")
        .count();
    format!(
        " Checks first: {killed} killed by {} of the run's own checks before the full command.",
        checks.len()
    )
}

/// The most checks of the run's own spec that run first for one mutant.
const CHECKS_FIRST: usize = 8;

/// The words of a command that runs one program with plain words: no quotes, operators,
/// expansions or redirects, and no `--`. `None` for any other command.
fn plain_words(command: &str) -> Option<Vec<String>> {
    if command.contains(|c: char| "|&;<>()$`\\\"'*?[]{}~!#\n\r".contains(c)) {
        return None;
    }
    let words = command::words(command);
    (!words.iter().any(|word| word == "--")).then_some(words)
}

/// The test runner of a command: its first two words after any `NAME=value` words, such as
/// `./runner test`.
fn runner_of(words: &[String]) -> Option<&[String]> {
    let start = words.iter().position(|word| !word.contains('='))?;
    words.get(start..start + 2)
}

/// The `### Checks` commands of the run's spec that run first for a mutant on the classic
/// path: each runs the same test runner as `command`, with plain words only (contract,
/// "Mutation: the run's checks first"). Build ran each of them green. Empty when the spec
/// cannot be read.
fn checks_first(ctx: &Ctx, command: &str) -> Vec<String> {
    fs::read_to_string(crate::steps::change_dir(ctx).join("spec.md"))
        .map(|spec| checks_of_spec(&spec, command))
        .unwrap_or_default()
}

/// The checks of the spec text `spec` that run first, as [`checks_first`] chooses them.
fn checks_of_spec(spec: &str, command: &str) -> Vec<String> {
    let Some(selected) = plain_words(command) else {
        return Vec::new();
    };
    let Some(selected) = runner_of(&selected) else {
        return Vec::new();
    };
    let Ok(spec) = adlc_ticket::spec::parse(spec) else {
        return Vec::new();
    };
    let mut checks = Vec::new();
    for check in spec.checks() {
        let check = check.command.trim().to_owned();
        let same = plain_words(&check).is_some_and(|words| runner_of(&words) == Some(selected));
        if same && check != command && !checks.contains(&check) && checks.len() < CHECKS_FIRST {
            checks.push(check);
        }
    }
    checks
}

/// The most files that the nothing-to-mutate notice names one by one.
const NOTHING_TO_MUTATE_FILES_SHOWN: usize = 3;

/// One sentence naming files whose changed code produced no mutant. A file keeps its path
/// only when another file has the same name. `None` when `lines` names no line.
pub fn nothing_to_mutate_notice(lines: &Value) -> Option<String> {
    let files: Vec<&str> = lines
        .as_object()?
        .iter()
        .filter(|(_, lines)| {
            lines
                .as_array()
                .is_some_and(|lines| lines.iter().any(|line| line.as_u64().is_some()))
        })
        .map(|(file, _)| file.as_str())
        .collect();
    if files.is_empty() {
        return None;
    }
    fn name(file: &str) -> &str {
        file.split('/').next_back().unwrap_or(file)
    }
    let mut names: Vec<String> = files
        .iter()
        .take(NOTHING_TO_MUTATE_FILES_SHOWN)
        .map(|file| {
            let shared = files
                .iter()
                .filter(|other| name(other) == name(file))
                .count()
                > 1;
            let shown = if shared { *file } else { name(file) };
            let shown: String = shown
                .chars()
                .filter(|c| !c.is_control() && !['\u{2028}', '\u{2029}'].contains(c))
                .map(|c| match c {
                    '`' => '\'',
                    '@' => '＠',
                    _ => c,
                })
                .collect();
            format!("`{shown}`")
        })
        .collect();
    if files.len() > NOTHING_TO_MUTATE_FILES_SHOWN {
        names.push(format!(
            "{} more",
            files.len() - NOTHING_TO_MUTATE_FILES_SHOWN
        ));
    }
    let named = match names.len() {
        1 => names.remove(0),
        2 => names.join(" and "),
        _ => format!(
            "{} and {}",
            names[..names.len() - 1].join(", "),
            names.last().unwrap()
        ),
    };
    Some(format!(
        "Mutation testing had nothing to test in {named}, so the run goes on."
    ))
}

/// The reason when changed executable code produced no mutant at all.
/// Comment, blank, attribute, import and declaration-only changes hold no code.
fn no_mutants_reason(generated: &Generated) -> Option<String> {
    (generated.mutants.is_empty() && generated.code_lines.values().any(|lines| !lines.is_empty()))
        .then(|| "No mutation rule matches the changed code.".into())
}

#[cfg(test)]
mod command_runner_tests;

#[cfg(test)]
mod recheck_tests;

#[cfg(test)]
mod name_tests;

#[cfg(test)]
mod explained_tests;

#[cfg(test)]
mod runaway_tests;

#[cfg(all(test, unix))]
mod coverage_tests;

#[cfg(all(test, unix))]
mod switched_tests;

#[cfg(all(test, unix))]
mod parallel_tests;

#[cfg(test)]
mod switched_files_tests;
