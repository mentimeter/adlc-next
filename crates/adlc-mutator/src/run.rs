use crate::{Mutant, MutatorError, RunResult, Runner};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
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
fn write(path: &Path, bytes: &[u8]) -> Result<(), MutatorError> {
    let last = fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    fs::write(path, bytes).map_err(error)?;
    let time = SystemTime::now().max(last + Duration::from_secs(2));
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(time))
        .map_err(error)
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
    write(
        &path(top, file)?,
        &fs::read(state.join("restore.bin")).map_err(error)?,
    )?;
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
        write(&self.file, &self.original)?;
        fs::remove_file(self.state.join("restore.json")).map_err(error)?;
        fs::remove_file(self.state.join("restore.bin")).map_err(error)?;
        self.armed = false;
        Ok(())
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
        fs::write(state.join("restore.bin"), &original).map_err(error)?;
        fs::write(
            state.join("restore.json.tmp"),
            json!({"file":mutant.file}).to_string(),
        )
        .and_then(|()| fs::rename(state.join("restore.json.tmp"), state.join("restore.json")))
        .map_err(error)?;
        let mut restore = Restore {
            file,
            original,
            state: state.to_path_buf(),
            armed: true,
        };
        write(&restore.file, &mutant.apply(&restore.original))?;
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
        let ran = runner.run(allowed);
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
        }
        .into();
        mutant.ms = start.elapsed().as_millis();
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
