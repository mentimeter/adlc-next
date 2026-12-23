//! Runs a repository format check on one probe file and reads whether its output names that
//! file. `doctor` and `init` use it to find a format check that rewrites run documents
//! (contract §7.1, "Formatters and run documents"). `init` uses it to test a proposed format
//! check (contract §11.1, "Repository check proposals").
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest time one probe run may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(120);
/// The output that a probe keeps to look for the file name.
const PROBE_TAIL_BYTES: usize = 64 * 1024;

/// What one run of a check on a probe file showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    /// The check exited zero.
    Passed,
    /// The check failed and its output names the probe file.
    NamedFile,
    /// The check failed and its output does not name the probe file.
    FailedElsewhere,
    /// The check could not run, for example because its program is missing.
    NotRun(String),
}

/// A file that the probe writes and that it removes when it is dropped, in every case.
pub struct ProbeFile {
    path: PathBuf,
    /// The folder that the probe made for the file, removed with it.
    folder: Option<PathBuf>,
}

impl ProbeFile {
    /// Writes `text` to the new file `top/relative`. Refuses a path that already exists.
    pub fn create(top: &Path, relative: &str, text: &[u8]) -> Result<Self, String> {
        let path = top.join(relative);
        let parent = path
            .parent()
            .ok_or_else(|| format!("{relative} has no parent folder"))?;
        // The highest folder that the probe makes, so that it removes every folder it made.
        let folder = parent
            .ancestors()
            .take_while(|folder| !folder.exists())
            .last()
            .map(Path::to_path_buf);
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create the folder of {relative}: {error}"))?;
        let probe = Self { path, folder };
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe.path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, text))
            .map_err(|error| format!("cannot write the probe file {relative}: {error}"))?;
        Ok(probe)
    }

    /// Replaces the text of the file.
    pub fn write(&self, text: &[u8]) -> Result<(), String> {
        std::fs::write(&self.path, text)
            .map_err(|error| format!("cannot write the probe file: {error}"))
    }
}

impl Drop for ProbeFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// A probe file name that no other process of the core uses at the same time.
pub fn unique_name(stem: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "adlc-probe-{}-{}-{stem}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Runs `command` in `top` with `{files}` set to `relative`, the probe file.
pub fn run(top: &Path, command: &str, relative: &str) -> Ran {
    let limits = adlc_packs::command::Limits {
        id: "format-probe".into(),
        timeout: PROBE_TIMEOUT,
        tail_bytes: PROBE_TAIL_BYTES,
        ..Default::default()
    };
    let ran = adlc_packs::trace::without_causes(|| {
        adlc_packs::command::run_args(top, command, &[relative.to_owned()], &limits)
    });
    match ran {
        Err(error) => Ran::NotRun(error.message),
        Ok(ran) if ran.exit == adlc_packs::command::Exit::TimedOut => Ran::NotRun(format!(
            "it ran longer than {} seconds",
            PROBE_TIMEOUT.as_secs()
        )),
        Ok(ran) if ran.passed() => Ran::Passed,
        Ok(ran) => {
            let absolute = top.join(relative);
            if adlc_packs::steps::format_output_names(
                &ran.tail,
                relative,
                &absolute.to_string_lossy(),
            ) {
                Ran::NamedFile
            } else {
                Ran::FailedElsewhere
            }
        }
    }
}

/// The result of the format check test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The check passes the copy and fails on the changed copy, and names it.
    Formats,
    /// The check is not a format check by the test. The text says why.
    NotFormat(String),
    /// The test could not run. The text says why.
    Skipped(String),
}

/// Tests whether `command` is a format check (contract §11.1, "Repository check
/// proposals"). It copies `source`, a tracked file, to a probe file next to it. The check
/// must pass the copy. With blank lines added at the end, it must fail and name the copy.
/// The probe file is removed in every case.
pub fn test_format_check(top: &Path, command: &str, source: &str) -> Verdict {
    let text = match std::fs::read(top.join(source)) {
        Ok(text) => text,
        Err(error) => return Verdict::Skipped(format!("cannot read {source}: {error}")),
    };
    let (folder, name) = match source.rsplit_once('/') {
        Some((folder, name)) => (format!("{folder}/"), name),
        None => (String::new(), source),
    };
    let relative = format!("{folder}{}", unique_name(name));
    let before = tracked_changes(top);
    let verdict = run_test(top, command, source, &relative, text);
    // A check that rewrites tracked files is no format check; say so, as init cannot undo it.
    let after = tracked_changes(top);
    if before != after {
        return Verdict::NotFormat(format!(
            "it changed tracked files ({}); check them with git diff",
            after
                .iter()
                .filter(|path| !before.contains(path))
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    verdict
}

/// The tracked files that differ from the index or from `HEAD`. Empty when git cannot say.
fn tracked_changes(top: &Path) -> Vec<String> {
    std::process::Command::new("git")
        .args(["status", "--porcelain", "-z", "--untracked-files=no"])
        .current_dir(top)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|entry| entry.len() > 3)
                .map(|entry| String::from_utf8_lossy(&entry[3..]).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn run_test(top: &Path, command: &str, source: &str, relative: &str, text: Vec<u8>) -> Verdict {
    let probe = match ProbeFile::create(top, relative, &text) {
        Ok(probe) => probe,
        Err(error) => return Verdict::Skipped(error),
    };
    match run(top, command, relative) {
        Ran::Passed => {}
        Ran::NotRun(why) => return Verdict::Skipped(why),
        Ran::NamedFile | Ran::FailedElsewhere => {
            return Verdict::NotFormat(format!("it fails on an unchanged copy of {source}"));
        }
    }
    let mut changed = text;
    changed.extend_from_slice(b"\n\n\n");
    if let Err(error) = probe.write(&changed) {
        return Verdict::Skipped(error);
    }
    let verdict = match run(top, command, relative) {
        Ran::NamedFile => Verdict::Formats,
        Ran::Passed => Verdict::NotFormat(format!(
            "it passes a copy of {source} with blank lines added at the end"
        )),
        Ran::FailedElsewhere => Verdict::NotFormat(format!(
            "its output does not name the changed copy of {source}"
        )),
        Ran::NotRun(why) => Verdict::Skipped(why),
    };
    drop(probe);
    verdict
}

/// The tracked files of the repository, in git's order. Empty when git cannot list them.
pub fn tracked_files(top: &Path) -> Vec<String> {
    std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(top)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .filter_map(|path| std::str::from_utf8(path).ok().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
