//! Copies of test repositories, and running their test commands.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A folder that is deleted when this value is dropped.
pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    /// Makes a new empty folder under `base`, named after `label`.
    pub fn new(base: &Path, label: &str) -> io::Result<Self> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = base.join(format!("{label}-{}-{nanos}-{n}", std::process::id()));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Copies the folder `from` into `to`, leaving out `target/` build output.
/// Each name must be one plain path component, so a copy never leaves `to`.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "target" {
            continue;
        }
        let mut parts = Path::new(&name).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}: {name:?} is not a plain file name", from.display()),
            ));
        }
        let source = entry.path();
        let dest = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_tree(&source, &dest)?;
        } else {
            fs::copy(&source, &dest)?;
        }
    }
    Ok(())
}

/// The outcome of a test command.
pub struct Outcome {
    pub passed: bool,
    /// Standard output and error, for messages.
    pub output: String,
}

/// Runs a test command of a vector in `dir`, with build output in
/// `target_dir`. Only `cargo test …` is accepted, so a vector cannot run any
/// other program. It runs the cargo that runs this suite, with the words
/// after `cargo` as separate arguments and no shell.
pub fn run_test_command(command: &str, dir: &Path, target_dir: &Path) -> Result<Outcome, String> {
    let words: Vec<&str> = command.split_whitespace().collect();
    let ["cargo", "test", args @ ..] = words.as_slice() else {
        return Err(format!(
            "test command {command:?} is not `cargo test …`; the Rust test repository runs only cargo test"
        ));
    };
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(&cargo)
        .arg("test")
        .args(args)
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", target_dir)
        .output()
        .map_err(|e| format!("cannot run {command:?} in {}: {e}", dir.display()))?;
    Ok(Outcome {
        passed: output.status.success(),
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    })
}

/// Replaces `from` with `to` on line `line` (from 1) of `text`. Fails unless
/// `from` appears exactly once on that line.
pub fn replace_on_line(text: &str, line: usize, from: &str, to: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len() + to.len());
    let mut found = false;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        if index + 1 == line {
            let count = raw.matches(from).count();
            if count != 1 {
                return Err(format!(
                    "line {line} holds {from:?} {count} times; it must hold it once"
                ));
            }
            out.push_str(&raw.replacen(from, to, 1));
            found = true;
        } else {
            out.push_str(raw);
        }
    }
    if found {
        Ok(out)
    } else {
        Err(format!("the file has no line {line}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_only_cargo_test() {
        let here = Path::new(".");
        for bad in ["", "sh -c true", "cargo build", "rm -rf x"] {
            let err = run_test_command(bad, here, here).err().unwrap_or_default();
            assert!(err.contains("not `cargo test"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn replaces_once_on_the_line() {
        let text = "a > 1\nb > 2\n";
        assert_eq!(
            replace_on_line(text, 2, ">", ">=").unwrap(),
            "a > 1\nb >= 2\n"
        );
        assert!(
            replace_on_line(text, 3, ">", ">=")
                .unwrap_err()
                .contains("no line 3")
        );
        assert!(
            replace_on_line("a > b > c\n", 1, ">", "<")
                .unwrap_err()
                .contains("2 times")
        );
        assert!(
            replace_on_line(text, 1, "<", ">")
                .unwrap_err()
                .contains("0 times")
        );
    }
}
