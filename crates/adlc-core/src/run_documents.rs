//! Keep plan files committable using the same ignore sources as a person's git.
use crate::git::{Repo, git, git_input};
use crate::refusal::Refusal;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};

const PROBES: &[u8] = b".adlc/changes/T-0/spec.md\0.adlc/changes/T-0/ticket.json\0";
const SHORT: &[&str] = &["!/.adlc/changes/", "!/.adlc/changes/**"];
const LONG: &[&str] = &[
    "!/.adlc/",
    "/.adlc/*",
    "!/.adlc/changes/",
    "!/.adlc/changes/**",
];

#[derive(Debug)]
pub(crate) struct Ignored {
    pub source: String,
    pub lines: Option<&'static [&'static str]>,
    file: String,
    line: String,
    pattern: String,
}

fn refused(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "run-documents-check",
        message,
        "Check git's ignore files and folder permissions, then repeat the request.",
    )
}

fn probe(
    top: &Path,
    work_tree: Option<&Path>,
    verbose: bool,
    input: &[u8],
) -> Result<Output, Refusal> {
    let work_tree = work_tree.map(|path| format!("--work-tree={}", path.display()));
    let mut args = vec!["-c", "core.fsmonitor=false"];
    if let Some(work_tree) = work_tree.as_deref() {
        args.push(work_tree);
    }
    args.extend(["check-ignore", "--no-index", "-z", "--stdin"]);
    if verbose {
        args.push("-v");
    }
    git_input(top, &args, input)
}

fn is_ignored(output: &Output) -> Result<bool, Refusal> {
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(refused(format!(
            "Cannot check whether run documents are ignored: {}.",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

pub(crate) fn check(top: &Path) -> Result<Option<Ignored>, Refusal> {
    let output = probe(top, None, false, PROBES)?;
    if output.status.code() == Some(128)
        && git(
            top,
            &["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"],
        )
        .is_err()
    {
        return Ok(None);
    }
    if !is_ignored(&output)? {
        return Ok(None);
    }
    // Only ask for the deciding rule on paths the non-verbose probe found ignored.
    // Verbose check-ignore also returns success for a matching negation.
    let verbose = probe(top, None, true, &output.stdout)?;
    is_ignored(&verbose)?;
    let mut ignored = deciding_rule(top, &verbose.stdout)?;
    let simulation = Simulation::new(top)?;
    let original = fs::read_to_string(simulation.0.join(".gitignore"))
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Ok(String::new())
            } else {
                Err(error)
            }
        })
        .map_err(|e| refused(format!("Cannot read .gitignore: {e}.")))?;
    for lines in [SHORT, LONG] {
        fs::write(simulation.0.join(".gitignore"), append(&original, lines))
            .map_err(|e| refused(format!("Cannot simulate .gitignore: {e}.")))?;
        let output = probe(top, Some(&simulation.0), false, PROBES)?;
        if !is_ignored(&output)? {
            ignored.lines = Some(lines);
            break;
        }
        if lines == LONG {
            // Un-excluding the parent can reveal a nested rule hidden by it.
            let verbose = probe(top, Some(&simulation.0), true, &output.stdout)?;
            is_ignored(&verbose)?;
            ignored = deciding_rule(&simulation.0, &verbose.stdout)?;
        }
    }
    Ok(Some(ignored))
}

fn deciding_rule(top: &Path, output: &[u8]) -> Result<Ignored, Refusal> {
    let fields: Vec<_> = output.split(|byte| *byte == 0).collect();
    if fields.len() < 4 {
        return Err(refused(
            "Git did not name the ignore rule for run documents.",
        ));
    }
    let file = String::from_utf8_lossy(fields[0]).into_owned();
    let file = Path::new(&file)
        .strip_prefix(top)
        .unwrap_or(Path::new(&file))
        .to_string_lossy()
        .into_owned();
    let line = String::from_utf8_lossy(fields[1]).into_owned();
    let pattern = String::from_utf8_lossy(fields[2]).into_owned();
    Ok(Ignored {
        source: format!("{file}:{line}:{pattern}"),
        file,
        line,
        pattern,
        lines: None,
    })
}

pub(crate) fn require_committable(repo: &Repo) -> Result<(), Refusal> {
    if let Some(ignored) = check(&repo.top)? {
        return Err(Refusal::new(
            "run-documents-ignored",
            format!(
                ".adlc/changes/ is ignored by `{}`, so this run's plan files cannot be committed.",
                ignored.source
            ),
            fix_text(&ignored),
        ));
    }
    Ok(())
}

pub(crate) fn fix_text(ignored: &Ignored) -> String {
    match ignored.lines {
        Some(lines) => format!(
            "Add these lines at the end of .gitignore: {}, or run adlc-next init. Commit .gitignore, then call start again.",
            lines
                .iter()
                .map(|line| format!("`{line}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        ),
        None => format!(
            "Remove line {} (`{}`) of {}, commit it, then call start again.",
            ignored.line, ignored.pattern, ignored.file
        ),
    }
}

pub(crate) fn append(original: &str, lines: &[&str]) -> String {
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut text = original.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push_str(newline);
    }
    for line in lines {
        text.push_str(line);
        text.push_str(newline);
    }
    text
}

struct Simulation(PathBuf);

impl Simulation {
    fn new(top: &Path) -> Result<Self, Refusal> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "adlc-run-documents-{}-{nonce:x}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(&path)
            .map_err(|e| refused(format!("Cannot create an ignore simulation folder: {e}.")))?;
        let simulation = Self(path);
        for name in [".gitignore", ".adlc/.gitignore", ".adlc/changes/.gitignore"] {
            // Git does not read symlinked or non-regular ignore files.
            match fs::symlink_metadata(top.join(name)) {
                Ok(metadata) if metadata.file_type().is_file() => {}
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(refused(format!("Cannot inspect {name}: {e}."))),
            }
            let bytes = match fs::read(top.join(name)) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(refused(format!("Cannot read {name}: {e}."))),
            };
            let target = simulation.0.join(name);
            fs::create_dir_all(target.parent().unwrap())
                .and_then(|()| fs::write(target, bytes))
                .map_err(|e| refused(format!("Cannot simulate {name}: {e}.")))?;
        }
        Ok(simulation)
    }
}

impl Drop for Simulation {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn repo(rule: &str) -> PathBuf {
        let top = crate::testutil::temp_dir("run-documents");
        for args in [
            vec!["init", "--quiet"],
            vec!["config", "core.excludesFile", "empty-excludes"],
        ] {
            let output = Command::new("git")
                .current_dir(&top)
                .env("GIT_CONFIG_GLOBAL", top.join("absent-global"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        fs::write(top.join("empty-excludes"), "").unwrap();
        fs::write(top.join(".gitignore"), rule).unwrap();
        top
    }

    #[test]
    fn two_line_block_is_preferred() {
        for rule in [
            ".adlc/*\n",
            "/.adlc/*\n",
            ".adlc/**\n",
            "*.md\n",
            "changes\n",
            ".adlc/*\n!.adlc/config.json\n",
        ] {
            let top = repo(rule);
            let ignored = check(&top).unwrap().unwrap();
            assert_eq!(ignored.lines, Some(SHORT), "{rule}");
            assert!(ignored.source.starts_with(".gitignore:"), "{ignored:?}");
            assert_eq!(fs::read_to_string(top.join(".gitignore")).unwrap(), rule);
            assert!(!top.join(".adlc").exists());
        }
    }

    #[test]
    fn parent_excluded_needs_four() {
        for rule in [".adlc\n", ".adlc/\n", "*\n!source/\n"] {
            let top = repo(rule);
            assert_eq!(check(&top).unwrap().unwrap().lines, Some(LONG), "{rule}");
        }
    }

    #[test]
    fn negated_match_is_not_ignored() {
        let top = repo(".adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n");
        assert!(check(&top).unwrap().is_none());
    }

    #[test]
    fn outside_repo_is_not_an_error() {
        let top = crate::testutil::temp_dir("run-documents-outside");
        assert!(check(&top).unwrap().is_none());
    }
}
