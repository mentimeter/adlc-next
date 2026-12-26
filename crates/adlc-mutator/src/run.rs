use crate::{Mutant, MutatorError, RunResult, Runner, SyntaxCheck};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime},
};
fn error(e: impl std::fmt::Display) -> MutatorError {
    MutatorError::new(format!("Cannot run or restore mutant: {e}."))
}
fn path(top: &Path, file: &str) -> Result<PathBuf, MutatorError> {
    if file.is_empty()
        || file.contains(['\\', ':'])
        || file.split('/').any(|p| ["", ".", ".."].contains(&p))
    {
        return Err(error("invalid relative file path"));
    }
    let target = top.join(file);
    let canonical = target.canonicalize().map_err(error)?;
    if !canonical.starts_with(top.canonicalize().map_err(error)?) {
        return Err(error("file leaves repository"));
    }
    Ok(target)
}
fn temporary(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    path.parent().expect("source has a parent").join(format!(
        ".adlc-mutation-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}
fn write(path: &Path, temporary: &Path, bytes: &[u8], advance: bool) -> Result<(), MutatorError> {
    // Replace the referent, not a source symlink pointing at it.
    let path = path.canonicalize().map_err(error)?;
    let last = fs::metadata(&path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let parent = path.parent().expect("canonical source has a parent");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)
        .map_err(error)?;
    let replaced = (|| {
        file.write_all(bytes).map_err(error)?;
        file.set_permissions(fs::metadata(&path).map_err(error)?.permissions())
            .map_err(error)?;
        file.sync_all().map_err(error)?;
        drop(file);
        fs::rename(temporary, &path).map_err(error)
    })();
    if replaced.is_err() {
        let _ = fs::remove_file(temporary);
    }
    replaced?;
    let now = adlc_base::clock::system_now();
    let time = if advance {
        now.max(last + Duration::from_secs(2))
    } else {
        now
    };
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|f| {
            f.set_modified(time)?;
            f.sync_all()
        })
        .map_err(error)?;
    sync_dir(parent)
}
fn sync_dir(path: &Path) -> Result<(), MutatorError> {
    // Windows does not support opening directories through std::fs::File.
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(error)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn save_synced(path: &Path, bytes: &[u8]) -> Result<(), MutatorError> {
    let mut file = fs::File::create(path).map_err(error)?;
    file.write_all(bytes).map_err(error)?;
    file.sync_all().map_err(error)
}
/// What a leftover restore journal would do to its source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// The source still holds the recorded mutant. Recovery restores the original.
    Mutant,
    /// The source already holds the original. Recovery only clears the journal.
    Restored,
    /// The source holds other bytes. Recovery refuses, so it overwrites no later edits.
    Changed,
    /// `restore.bin` does not match `originalSha256`. Recovery refuses and leaves the source alone.
    BadBackup,
}
/// A restore journal left in `state`, and the file it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub file: String,
    pub leftover: Leftover,
}
/// Read the restore journal in `state` without changing any file.
/// `Ok(None)` means no journal is left.
pub fn pending(top: &Path, state: &Path) -> Result<Option<Pending>, MutatorError> {
    let bytes = match fs::read(state.join("restore.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e)),
    };
    let journal: Value = serde_json::from_slice(&bytes).map_err(error)?;
    let file = journal["file"]
        .as_str()
        .ok_or_else(|| error("journal needs file"))?
        .to_owned();
    let original = fs::read(state.join("restore.bin")).map_err(error)?;
    let digest = |bytes: &[u8]| adlc_base::lower_hex(&Sha256::digest(bytes));
    let leftover = if journal["originalSha256"].as_str() != Some(digest(&original).as_str()) {
        Leftover::BadBackup
    } else {
        let current = fs::read(path(top, &file)?).map_err(error)?;
        if current == original {
            Leftover::Restored
        } else if journal["mutantSha256"].as_str() == Some(digest(&current).as_str()) {
            Leftover::Mutant
        } else {
            Leftover::Changed
        }
    };
    Ok(Some(Pending { file, leftover }))
}
pub fn recover(top: &Path, state: &Path) -> Result<(), MutatorError> {
    let bytes = match fs::read(state.join("restore.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(error(e)),
    };
    let journal: Value = serde_json::from_slice(&bytes).map_err(error)?;
    let file = journal["file"]
        .as_str()
        .ok_or_else(|| error("journal needs file"))?;
    let target = path(top, file)?;
    let original = fs::read(state.join("restore.bin")).map_err(error)?;
    let digest = adlc_base::lower_hex(&Sha256::digest(&original));
    if journal["originalSha256"].as_str() != Some(digest.as_str()) {
        return Err(MutatorError {
            message: format!("Cannot recover `{file}`: restore.bin does not match originalSha256."),
            next: "Restore a verified copy of the original bytes to restore.bin, then call done again. Keep the source and restore.json unchanged until recovery succeeds.".into(),
        });
    }
    let target = target.canonicalize().map_err(error)?;
    let temporary = match journal.get("temporary") {
        Some(value) => {
            let name = value
                .as_str()
                .ok_or_else(|| error("invalid temporary name"))?;
            let valid = name
                .strip_prefix(".adlc-mutation-")
                .and_then(|s| s.strip_suffix(".tmp"))
                .and_then(|s| s.split_once('-'))
                .is_some_and(|(pid, count)| {
                    !pid.is_empty()
                        && !count.is_empty()
                        && pid.bytes().chain(count.bytes()).all(|b| b.is_ascii_digit())
                });
            if !valid {
                return Err(error("invalid temporary name"));
            }
            target
                .parent()
                .expect("canonical source has a parent")
                .join(name)
        }
        None => temporary(&target),
    };
    match fs::remove_file(&temporary) {
        Ok(()) => sync_dir(temporary.parent().expect("temporary has a parent"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(error(e)),
    }
    let current = fs::read(&target).map_err(error)?;
    if current != original {
        let digest = adlc_base::lower_hex(&Sha256::digest(&current));
        if journal["mutantSha256"].as_str() != Some(digest.as_str()) {
            return Err(MutatorError {
                message: format!("Cannot recover `{file}`: its bytes are neither the original nor the recorded mutant."),
                next: "Save any later edits, restore the original from restore.bin or the recorded mutant, then call done again. Keep restore.json until recovery succeeds.".into(),
            });
        }
        write(&target, &temporary, &original, false)?;
    } else {
        // A crash after Restore::restore's write can leave its cache-busting time.
        // Preserve real timestamps on files that were already restored normally.
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .map_err(error)?;
        let now = adlc_base::clock::system_now();
        if file.metadata().and_then(|m| m.modified()).map_err(error)? > now {
            file.set_modified(now).map_err(error)?;
            file.sync_all().map_err(error)?;
        }
    }
    fs::remove_file(state.join("restore.json")).map_err(error)?;
    fs::remove_file(state.join("restore.bin")).map_err(error)
}
struct Restore {
    file: PathBuf,
    temporary: PathBuf,
    original: Vec<u8>,
    state: PathBuf,
    armed: bool,
}
impl Restore {
    fn restore(&mut self) -> Result<(), MutatorError> {
        write(&self.file, &self.temporary, &self.original, true)?;
        fs::remove_file(self.state.join("restore.json")).map_err(error)?;
        fs::remove_file(self.state.join("restore.bin")).map_err(error)?;
        self.armed = false;
        Ok(())
    }
}

#[derive(Default)]
// Keep intermediate restores increasing on coarse clocks; normalize every touched
// file only when the call exits, including errors and unwinding.
struct ResetTimes(BTreeSet<PathBuf>);
impl ResetTimes {
    fn finish(&mut self) -> Result<(), MutatorError> {
        for file in &self.0 {
            fs::OpenOptions::new()
                .write(true)
                .open(file)
                .and_then(|file| file.set_modified(adlc_base::clock::system_now()))
                .map_err(error)?;
        }
        self.0.clear();
        Ok(())
    }
}
impl Drop for ResetTimes {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
impl Drop for Restore {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.restore();
        }
    }
}
pub fn save(state: &Path, value: &Value) -> Result<(), MutatorError> {
    fs::create_dir_all(state).map_err(error)?;
    adlc_base::write_atomic(&state.join("result.json"), format!("{value}\n").as_bytes())
        .map_err(error)
}
pub fn run(
    top: &Path,
    state: &Path,
    mutants: &mut [Mutant],
    deadline: Instant,
    timeout: Duration,
    runner: &mut impl Runner,
) -> Result<(), MutatorError> {
    run_reporting(top, state, mutants, deadline, timeout, runner, &mut |_| {})
}

/// Runs the mutants as [`run`] does, and calls `decided` with each mutant as soon as it has an
/// outcome and `result.json` holds it. A cut mutant stays pending and is not reported.
pub fn run_reporting(
    top: &Path,
    state: &Path,
    mutants: &mut [Mutant],
    deadline: Instant,
    timeout: Duration,
    runner: &mut impl Runner,
    decided: &mut dyn FnMut(&Mutant),
) -> Result<(), MutatorError> {
    let mut times = ResetTimes::default();
    let result = run_inner(
        top, state, mutants, deadline, timeout, runner, decided, &mut times,
    );
    result.and(times.finish())
}
fn align_line_endings(mutant: &mut Mutant, source: &[u8]) -> Result<(), MutatorError> {
    let differs = || error("source differs from generated mutant; regenerate mutations");
    let text = std::str::from_utf8(source).map_err(|_| differs())?;
    let line_start = if mutant.line == 1 {
        0
    } else {
        text.match_indices('\n')
            .nth(mutant.line.saturating_sub(2))
            .map(|(at, _)| at + 1)
            .ok_or_else(differs)?
    };
    let column = mutant.column.checked_sub(1).ok_or_else(differs)?;
    let line = text[line_start..].split('\n').next().ok_or_else(differs)?;
    let start = line
        .char_indices()
        .nth(column)
        .map(|(at, _)| line_start + at)
        .ok_or_else(differs)?;
    let prefix = &text[..start];
    let crlf = prefix.matches("\r\n").count();
    let lf = prefix.bytes().filter(|b| *b == b'\n').count();
    // Generation and execution can straddle Git's CRLF conversion. Only accept
    // offsets explained by line endings, and still verify the exact target bytes.
    if ![start, start - crlf, start + lf - crlf].contains(&mutant.start)
        || mutant.end.checked_sub(mutant.start) != Some(mutant.original.len())
        || source.get(start..start + mutant.original.len()) != Some(mutant.original.as_bytes())
    {
        return Err(differs());
    }
    mutant.start = start;
    mutant.end = start + mutant.original.len();
    Ok(())
}
// The loop needs each input; a struct for them would only rename the arguments.
#[allow(clippy::too_many_arguments)]
fn run_inner(
    top: &Path,
    state: &Path,
    mutants: &mut [Mutant],
    deadline: Instant,
    timeout: Duration,
    runner: &mut impl Runner,
    decided: &mut dyn FnMut(&Mutant),
    times: &mut ResetTimes,
) -> Result<(), MutatorError> {
    recover(top, state)?;
    fs::create_dir_all(state).map_err(error)?;
    let mut finished_here = false;
    // The mutants that the runner decides without a rebuild run first. They are fast, so a
    // slow mutant before them must not use the time of the call.
    let mut order = (0..mutants.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| !runner.first(&mutants[*index]));
    for index in order {
        if mutants[index].outcome != "pending" {
            continue;
        }
        let left = deadline.saturating_duration_since(adlc_base::clock::now());
        if left.is_zero() {
            break;
        }
        // After a mutant finished in this call, start no mutant that the time left cannot
        // finish. It stays pending, and the next call gives it a whole budget.
        let fast = runner.first(&mutants[index]);
        if finished_here
            && expected_of_kind(
                mutants,
                runner.test_command(&mutants[index].file).map(|(c, _)| c),
                fast,
            )
            .is_some_and(|expected| left < expected)
        {
            break;
        }
        let mutant = &mut mutants[index];
        let start = adlc_base::clock::now();
        let waited = runner.waited();
        // The time that `before_classic` took, which is no part of the mutant's time.
        let mut gate = Duration::ZERO;
        let mut gate_waited = Duration::ZERO;
        let mut limit = runner.limit(timeout);
        let mut allowed = limit.min(left);
        // A runner with a switched build decides the mutant without a change to the source.
        let mut ran = None;
        // Runs before this mutant, such as a proof after the last one, are no part of it.
        let _ = runner.take_build_time();
        if runner.switches(mutant) {
            let left = runner.time_left(deadline);
            if left.is_zero() {
                break;
            }
            allowed = limit.min(left);
            if let Some((command, tests)) = runner.test_command(&mutant.file) {
                mutant.command = Some(command.into());
                mutant.tests = Some(tests);
            }
            ran = runner.run_switched(mutant, allowed)?;
        }
        if ran.is_none() {
            // The source holds its original bytes here. The runner may need a run on it before
            // the first mutant that it writes into the source.
            let started = adlc_base::clock::now();
            let waited_before = runner.waited();
            let go = runner.before_classic(deadline)?;
            gate = adlc_base::clock::since(started);
            // The gate's own waits are in `gate` already.
            gate_waited = runner.waited().saturating_sub(waited_before);
            if !go {
                break;
            }
            limit = runner.limit(timeout);
        }
        let (ran, killing_file, syntax_check, stopped_at, subset, build, killing_test) = match ran {
            Some(ran) => (
                ran,
                runner.take_killing_file(),
                None,
                runner.take_stopped_at(),
                None,
                runner.take_build_time(),
                runner.take_killing_test(),
            ),
            None => {
                let file = path(top, &mutant.file)?;
                let original = fs::read(&file).map_err(error)?;
                align_line_endings(mutant, &original)?;
                save_synced(&state.join("restore.bin"), &original)?;
                sync_dir(state)?;
                let mutated = mutant.apply(&original);
                let temporary = temporary(&file.canonicalize().map_err(error)?);
                save_synced(
                    &state.join("restore.json.tmp"),
                    json!({"file":mutant.file,"temporary":temporary.file_name().and_then(|s| s.to_str()),"originalSha256":adlc_base::lower_hex(&Sha256::digest(&original)),"mutantSha256":adlc_base::lower_hex(&Sha256::digest(&mutated))})
                        .to_string().as_bytes(),
                )?;
                fs::rename(state.join("restore.json.tmp"), state.join("restore.json"))
                    .map_err(error)?;
                sync_dir(state)?;
                times.0.insert(file.clone());
                let mut restore = Restore {
                    file,
                    temporary,
                    original,
                    state: state.to_path_buf(),
                    armed: true,
                };
                write(&restore.file, &restore.temporary, &mutated, true)?;
                let left = runner.time_left(deadline);
                if left.is_zero() {
                    restore.restore()?;
                    break;
                }
                allowed = limit.min(left);
                if let Some((command, tests)) = runner.test_command(&mutant.file) {
                    mutant.command = Some(command.into());
                    mutant.tests = Some(tests);
                }
                let ran = runner.run_mutant(mutant, allowed);
                let killing_file = runner.take_killing_file();
                let syntax_check = runner.take_syntax_check();
                let stopped_at = runner.take_stopped_at();
                let subset = runner.take_subset();
                let build = runner.take_build_time();
                let killing_test = runner.take_killing_test();
                restore.restore()?;
                let ran = ran?;
                runner.after_restore(deadline)?;
                (
                    ran,
                    killing_file,
                    syntax_check,
                    stopped_at,
                    subset,
                    build,
                    killing_test,
                )
            }
        };
        let decided_by = runner.take_command();
        let path = runner.take_path();
        let cut = ran == RunResult::Cut || (ran == RunResult::TimedOut && allowed < limit);
        if !cut {
            if let Some((command, tests)) = decided_by {
                mutant.command = Some(command);
                mutant.tests = Some(tests);
            }
            mutant.killing_file = killing_file.filter(|_| ran == RunResult::Failed);
            // The caller records the identity of the new killing file.
            mutant.killing_file_identity = None;
            mutant.stopped_at = stopped_at.filter(|_| ran == RunResult::Failed);
            mutant.killing_test =
                killing_test.filter(|_| matches!(ran, RunResult::Failed | RunResult::TimedOut));
            mutant.subset = subset;
            if let Some((decided, reach)) = path {
                mutant.path = Some(decided);
                mutant.reach = reach;
            }
            mutant.syntax_check = Some(syntax_check.unwrap_or_else(SyntaxCheck::not_run));
            mutant.outcome = match ran {
                RunResult::Passed => "survived",
                RunResult::Failed => "killed",
                RunResult::TimedOut => "timeout",
                RunResult::Unviable => "unviable",
                RunResult::Cut => unreachable!("a cut mutant stays pending"),
            }
            .into();
        }
        mutant.ms = adlc_base::clock::since(start)
            .saturating_sub(gate)
            .saturating_sub(
                runner
                    .waited()
                    .saturating_sub(waited)
                    .saturating_sub(gate_waited),
            )
            .as_millis();
        // The time before the runner started tests, such as a rebuild, and the rest.
        mutant.build_ms = build.map(|build| build.as_millis().min(mutant.ms));
        mutant.test_ms = mutant.build_ms.map(|build| mutant.ms - build);
        mutant.timeout_ms = allowed.as_millis();
        let mut result = match fs::read(state.join("result.json")) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(error)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(error(e)),
        };
        result["mutants"] = serde_json::to_value(&mutants).map_err(error)?;
        save(state, &result)?;
        if cut {
            break;
        }
        decided(&mutants[index]);
        finished_here = true;
    }
    Ok(())
}

/// The longest time of a finished mutant that ran `command` in this result. Carried mutants
/// ran under another result, so they do not count. Mutants that a switched build decided
/// do not count either. `None` without such a mutant.
pub fn expected(mutants: &[Mutant], command: Option<&str>) -> Option<Duration> {
    expected_of_kind(mutants, command, false)
}

/// The longest time of a finished mutant of the same kind in this result. For a mutant that
/// the runner decides without a rebuild, the kind is every mutant that the switched build
/// decided. For any other mutant, it is every other mutant that ran `command`. Carried
/// mutants ran under another result, so they do not count. `None` without such a mutant.
fn expected_of_kind(mutants: &[Mutant], command: Option<&str>, fast: bool) -> Option<Duration> {
    let switched = |m: &Mutant| {
        matches!(
            m.path,
            Some(crate::DecidedBy::Switch | crate::DecidedBy::SwitchWhole)
        )
    };
    let command = command?;
    mutants
        .iter()
        .filter(|m| m.outcome != "pending" && !m.carried)
        .filter(|m| {
            if fast {
                switched(m)
            } else {
                !switched(m) && m.command.as_deref() == Some(command)
            }
        })
        .filter(|m| m.timeout_ms > 0)
        .map(|m| m.ms)
        .max()
        .map(|ms| Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX)))
}
