use crate::{Mutant, MutatorError, RunResult, Runner};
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
fn write(path: &Path, bytes: &[u8], advance: bool) -> Result<(), MutatorError> {
    // Replace the referent, not a source symlink pointing at it.
    let path = path.canonicalize().map_err(error)?;
    let last = fs::metadata(&path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let parent = path.parent().expect("canonical source has a parent");
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let temporary = parent.join(format!(
        ".adlc-mutation-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(error)?;
    let replaced = (|| {
        file.write_all(bytes).map_err(error)?;
        file.set_permissions(fs::metadata(&path).map_err(error)?.permissions())
            .map_err(error)?;
        file.sync_all().map_err(error)?;
        drop(file);
        fs::rename(&temporary, &path).map_err(error)
    })();
    if replaced.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    replaced?;
    let now = SystemTime::now();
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
    let digest = format!("{:x}", Sha256::digest(&original));
    if journal["originalSha256"].as_str() != Some(digest.as_str()) {
        return Err(MutatorError {
            message: format!("Cannot recover `{file}`: restore.bin does not match originalSha256."),
            next: "Restore a verified copy of the original bytes to restore.bin, then call done again. Keep the source and restore.json unchanged until recovery succeeds.".into(),
        });
    }
    let current = fs::read(&target).map_err(error)?;
    if current != original {
        let digest = format!("{:x}", Sha256::digest(&current));
        if journal["mutantSha256"].as_str() != Some(digest.as_str()) {
            return Err(MutatorError {
                message: format!("Cannot recover `{file}`: its bytes are neither the original nor the recorded mutant."),
                next: "Save any later edits, restore the original from restore.bin or the recorded mutant, then call done again. Keep restore.json until recovery succeeds.".into(),
            });
        }
        write(&target, &original, false)?;
    }
    fs::remove_file(state.join("restore.json")).map_err(error)?;
    fs::remove_file(state.join("restore.bin")).map_err(error)
}
struct Restore {
    file: PathBuf,
    original: Vec<u8>,
    state: PathBuf,
    armed: bool,
}
impl Restore {
    fn restore(&mut self) -> Result<(), MutatorError> {
        write(&self.file, &self.original, true)?;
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
                .and_then(|file| file.set_modified(SystemTime::now()))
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
    fs::write(state.join("result.json.tmp"), format!("{value}\n"))
        .and_then(|()| fs::rename(state.join("result.json.tmp"), state.join("result.json")))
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
    let mut times = ResetTimes::default();
    let result = run_inner(top, state, mutants, deadline, timeout, runner, &mut times);
    result.and(times.finish())
}
fn run_inner(
    top: &Path,
    state: &Path,
    mutants: &mut [Mutant],
    deadline: Instant,
    timeout: Duration,
    runner: &mut impl Runner,
    times: &mut ResetTimes,
) -> Result<(), MutatorError> {
    recover(top, state)?;
    fs::create_dir_all(state).map_err(error)?;
    let mut made_progress = false;
    for index in 0..mutants.len() {
        if mutants[index].outcome != "pending" {
            continue;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if made_progress && left.is_zero() {
            break;
        }
        let mutant = &mut mutants[index];
        let file = path(top, &mutant.file)?;
        let original = fs::read(&file).map_err(error)?;
        if original.get(mutant.start..mutant.end) != Some(mutant.original.as_bytes()) {
            return Err(error(
                "source differs from generated mutant; regenerate mutations",
            ));
        }
        save_synced(&state.join("restore.bin"), &original)?;
        sync_dir(state)?;
        let mutated = mutant.apply(&original);
        save_synced(
            &state.join("restore.json.tmp"),
            json!({"file":mutant.file,"originalSha256":format!("{:x}", Sha256::digest(&original)),"mutantSha256":format!("{:x}", Sha256::digest(&mutated))})
                .to_string().as_bytes(),
        )?;
        fs::rename(state.join("restore.json.tmp"), state.join("restore.json")).map_err(error)?;
        sync_dir(state)?;
        times.0.insert(file.clone());
        let mut restore = Restore {
            file,
            original,
            state: state.to_path_buf(),
            armed: true,
        };
        write(&restore.file, &mutated, true)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if made_progress && left.is_zero() {
            restore.restore()?;
            break;
        }
        let start = Instant::now();
        let allowed = if made_progress {
            timeout.min(left)
        } else {
            timeout
        };
        let ran = runner.run_mutant(&mutant.file, allowed);
        restore.restore()?;
        let ran = ran?;
        // Defer a budget cut only after this call has made progress. Otherwise
        // a long baseline and a hanging first mutant could repeat forever.
        if ran == RunResult::TimedOut && left < timeout && made_progress {
            break;
        }
        mutant.outcome = match ran {
            RunResult::Passed => "survived",
            RunResult::Failed => "killed",
            RunResult::TimedOut => "timeout",
            RunResult::Unviable => "unviable",
        }
        .into();
        mutant.ms = start.elapsed().as_millis();
        mutant.timeout_ms = allowed.as_millis();
        let mut result = match fs::read(state.join("result.json")) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(error)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(error(e)),
        };
        result["mutants"] = serde_json::to_value(&mutants).map_err(error)?;
        save(state, &result)?;
        made_progress = true;
    }
    Ok(())
}
