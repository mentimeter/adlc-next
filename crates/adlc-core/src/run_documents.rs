//! Keep plan files committable using the same ignore sources as a person's git.
use crate::git::{Repo, git, git_input};
use crate::refusal::Refusal;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};

const PROBES: &[u8] = b".adlc/changes/T-0/spec.md\0.adlc/changes/T-0/ticket.json\0";
const SHORT: &[&str] = &["!/.adlc/changes/", "!/.adlc/changes/**"];
pub(crate) const LONG: &[&str] = &[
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
    let excludes = if work_tree.is_some() {
        simulation_excludes(top)?
    } else {
        None
    };
    let mut args = vec!["-c", "core.fsmonitor=false"];
    if let Some(excludes) = excludes.as_deref() {
        args.extend(["-c", excludes]);
    }
    if let Some(work_tree) = work_tree.as_deref() {
        args.push(work_tree);
    }
    args.extend(["check-ignore", "--no-index", "-z", "--stdin"]);
    if verbose {
        args.push("-v");
    }
    git_input(top, &args, input)
}

fn simulation_excludes(top: &Path) -> Result<Option<String>, Refusal> {
    let output = git_input(
        top,
        &[
            "-c",
            "core.fsmonitor=false",
            "config",
            "--path",
            "--null",
            "--get",
            "core.excludesFile",
        ],
        &[],
    )?;
    match output.status.code() {
        Some(0) => {
            let value = String::from_utf8_lossy(&output.stdout);
            let path = Path::new(value.trim_end_matches('\0'));
            Ok((!path.as_os_str().is_empty() && path.is_relative())
                .then(|| format!("core.excludesFile={}", top.join(path).display())))
        }
        Some(1) => Ok(None),
        _ => Err(refused(format!(
            "Cannot read core.excludesFile: {}.",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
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

const REPAIR_MARKER: &[u8] = b"adlc-run-documents-repair/1\n";

fn repair_marker(repo: &Repo) -> Result<PathBuf, Refusal> {
    let gitdir =
        crate::existing_work::local::read(&repo.top, &["rev-parse", "--absolute-git-dir"])?;
    Ok(PathBuf::from(gitdir).join("adlc-next-run-documents-repair.pending"))
}

fn pending_repair(path: &Path) -> Result<bool, Refusal> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            let bytes = fs::read(path).map_err(|e| {
                refused(format!("Cannot read repair state {}: {e}.", path.display()))
            })?;
            if bytes != REPAIR_MARKER {
                return Err(refused(format!(
                    "Unrecognized repair state in {}. Review it before retrying.",
                    path.display()
                )));
            }
            Ok(true)
        }
        Ok(_) => Err(refused(format!(
            "Repair state {} is not a regular file. Review it before retrying.",
            path.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(refused(format!(
            "Cannot inspect repair state {}: {e}.",
            path.display()
        ))),
    }
}

fn clear_repair(path: &Path) -> Result<(), Refusal> {
    fs::remove_file(path).map_err(|e| {
        refused(format!(
            "Cannot clear repair state {}: {e}.",
            path.display()
        ))
    })
}

pub(crate) fn finish_start_repair(repo: &Repo) -> Result<(), Refusal> {
    let path = repair_marker(repo)?;
    if !pending_repair(&path)? {
        return Err(refused(
            "The pending .gitignore repair state disappeared. Review the repository before retrying.",
        ));
    }
    clear_repair(&path)
}

pub(crate) fn repair_for_start(
    repo: &Repo,
    clean_next: (&str, &str),
) -> Result<Option<String>, Refusal> {
    let marker = repair_marker(repo)?;
    if pending_repair(&marker)? {
        crate::statements::require_clean_for_start_repair(repo, clean_next).map_err(
            |mut refusal| {
                refusal.message = format!(
                    "A previous .gitignore repair is not yet cleared. {}",
                    refusal.message
                );
                refusal
            },
        )?;
        clear_repair(&marker)?;
    }
    if !is_ignored(&probe(&repo.top, None, false, PROBES)?)? {
        return Ok(None);
    }
    // Do not let the simulation follow a link or skip an unreadable nested rule.
    for (name, directory) in [
        (".gitignore", false),
        (".adlc", true),
        (".adlc/.gitignore", false),
        (".adlc/changes", true),
        (".adlc/changes/.gitignore", false),
    ] {
        let path = repo.top.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta)
                if if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                } =>
            {
                if !directory {
                    fs::read(&path).map_err(|e| refused(format!("Cannot read {name}: {e}.")))?;
                }
            }
            Ok(_) => {
                return Err(refused(format!(
                    "{name} is a symlink or the wrong file type. Replace it before retrying."
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(refused(format!("Cannot inspect {name}: {e}."))),
        }
    }
    let Some(ignored) = check(&repo.top)? else {
        return Ok(None);
    };
    let Some(lines) = ignored.lines else {
        return Err(Refusal::new(
            "run-documents-ignored",
            format!(
                ".adlc/changes/ is ignored by `{}`, so this run's plan files cannot be committed.",
                ignored.source
            ),
            start_fix_text(&ignored),
        ));
    };
    // The clean-tree reader does not inherit these overrides, but publication does.
    // Refuse rather than check one index or repository and commit another.
    for name in [
        "GIT_INDEX_FILE",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        if std::env::var_os(name).is_some() {
            return Err(refused(format!(
                "{name} overrides the repository or index. Unset it before retrying the repair."
            )));
        }
    }
    // A repair commit must never absorb pre-existing work, even for stub tables.
    crate::statements::require_clean_for_start_repair(repo, clean_next)?;
    if !crate::existing_work::local::output(&repo.top, &["rev-parse", "--verify", "HEAD^{commit}"])?
        .status
        .success()
    {
        // Never create a branch's first commit. Keep the refusals that rank above this
        // one, such as a detached HEAD or an open run. The unborn-branch refusal ranks
        // below it and would hide the ignore rule, so name that rule instead.
        match crate::existing_work::local::gather(repo) {
            Err(error) if error.code != "no-existing-work" => return Err(error),
            Ok(_) => return Err(refused("Cannot read HEAD before repairing .gitignore.")),
            Err(_) => {}
        }
        return Err(Refusal::new(
            "run-documents-ignored",
            format!(
                ".adlc/changes/ is ignored by `{}`, and this branch has no commit, so start cannot commit a .gitignore repair.",
                ignored.source
            ),
            start_fix_text(&ignored),
        ));
    }
    let git = || {
        adlc_evidence::git_publish_command(&repo.top)
            .map_err(|e| Refusal::new("run-documents-write", e.message, e.next))
    };
    let attributes = adlc_evidence::git_output(
        git()?.args([
            "-c",
            "core.fsmonitor=false",
            "check-attr",
            "-z",
            "filter",
            "--",
            ".gitignore",
        ]),
        &[],
    )
    .map_err(|e| refused(format!("Cannot inspect .gitignore attributes: {e}.")))?;
    let fields: Vec<_> = attributes.stdout.split(|b| *b == 0).collect();
    if !attributes.status.success()
        || fields.len() != 4
        || fields[0] != b".gitignore"
        || fields[1] != b"filter"
    {
        return Err(refused("Cannot inspect .gitignore's filter attribute."));
    }
    if !matches!(fields[2], b"unspecified" | b"unset") {
        return Err(refused(
            ".gitignore has a Git filter, so the core cannot safely commit its repair. Remove the filter or repair and commit the file yourself, then retry.",
        ));
    }
    let index = crate::existing_work::local::output(
        &repo.top,
        &["ls-files", "--stage", "-z", "--", ".gitignore"],
    )?;
    if !index.status.success() {
        return Err(refused("Cannot inspect .gitignore's index mode."));
    }
    if index.stdout.starts_with(b"100755 ") {
        return Err(refused(
            ".gitignore is executable. Repair and commit it yourself before starting.",
        ));
    }
    let mut add = git()?;
    let mut commit = git()?;
    let path = repo.top.join(".gitignore");
    let original = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o111 != 0 {
                    return Err(refused(
                        ".gitignore is executable. Repair and commit it yourself before starting.",
                    ));
                }
            }
            Some(
                fs::read_to_string(&path)
                    .map_err(|e| refused(format!("Cannot read .gitignore: {e}.")))?,
            )
        }
        Ok(_) => {
            return Err(refused(
                ".gitignore is a symlink or the wrong file type. Replace it before retrying.",
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(refused(format!("Cannot inspect .gitignore: {e}."))),
    };
    let repaired = append(original.as_deref().unwrap_or(""), lines);
    let mut state = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .map_err(|e| {
            refused(format!(
                "Cannot create repair state {}: {e}.",
                marker.display()
            ))
        })?;
    state
        .write_all(REPAIR_MARKER)
        .and_then(|()| state.sync_all())
        .map_err(|e| {
            refused(format!(
                "Cannot write repair state {}: {e}. Review it before retrying.",
                marker.display()
            ))
        })?;
    drop(state);
    write_repair(&path, original.as_deref(), &repaired)?;
    let failure = |verb: &str, error: &str| {
        Refusal::new(
            "run-documents-write",
            format!(
                "Cannot {verb} the .gitignore repair: {error}. The working copy may have changed."
            ),
            "Review the .gitignore change and its index entry, commit or restore it, then call start again.",
        )
    };
    for (verb, command) in [
        (
            "stage",
            add.args([
                "-c",
                "core.fsmonitor=false",
                "--literal-pathspecs",
                "add",
                "-f",
                "--",
                ".gitignore",
            ]),
        ),
        (
            "commit",
            commit.args([
                "-c",
                "core.fsmonitor=false",
                "--literal-pathspecs",
                "commit",
                "--no-verify",
                "-m",
                "chore(adlc): keep run documents committable",
                "--",
                ".gitignore",
            ]),
        ),
    ] {
        let unchanged = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
            && fs::read(&path).is_ok_and(|bytes| bytes == repaired.as_bytes());
        if !unchanged {
            return Err(failure(verb, ".gitignore changed during the repair"));
        }
        let _refs = adlc_evidence::git_runs(command);
        let output = command
            .output()
            .map_err(|e| failure(verb, &e.to_string()))?;
        if !output.status.success() {
            return Err(failure(
                verb,
                String::from_utf8_lossy(&output.stderr).trim(),
            ));
        }
    }
    Ok(Some(format!(
        "The core repaired and committed .gitignore so run documents can be committed (previously ignored by {}).",
        ignored.source
    )))
}

fn write_repair(path: &Path, original: Option<&str>, text: &str) -> Result<(), Refusal> {
    let error = |e| {
        refused(format!(
            "Cannot write .gitignore: {e}. Review it before retrying."
        ))
    };
    if original.is_none() {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(error)?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(error)?;
        return Ok(());
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = path.with_file_name(format!(
        ".gitignore.{}.{nonce:x}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let meta = fs::symlink_metadata(path).map_err(error)?;
        if !meta.is_file() {
            return Err(refused(
                ".gitignore is a symlink or the wrong file type. Replace it before retrying.",
            ));
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(error)?;
        file.set_permissions(meta.permissions())
            .and_then(|()| file.write_all(text.as_bytes()))
            .and_then(|()| file.sync_all())
            .map_err(error)?;
        drop(file);
        if !fs::symlink_metadata(path).map_err(error)?.is_file()
            || fs::read(path).map_err(error)? != original.unwrap().as_bytes()
        {
            return Err(refused(
                ".gitignore changed during repair. Review it before retrying.",
            ));
        }
        fs::rename(&temp, path).map_err(error)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn start_fix_text(ignored: &Ignored) -> String {
    if ignored.lines.is_some() {
        return format!(
            "{} Commit .gitignore, then call start again.",
            fix_text(ignored)
        );
    }
    let file = Path::new(&ignored.file);
    let repository_ignore = file.is_relative()
        && !file
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        && !file.starts_with(".git")
        && file.file_name().is_some_and(|name| name == ".gitignore");
    if repository_ignore {
        format!(
            "{} Commit {}, then call start again.",
            fix_text(ignored),
            ignored.file
        )
    } else {
        format!("{} Then call start again.", fix_text(ignored))
    }
}

pub(crate) fn fix_text(ignored: &Ignored) -> String {
    match ignored.lines {
        Some(lines) => format!(
            "Add these lines at the end of .gitignore: {}, or run adlc-next init.",
            lines
                .iter()
                .map(|line| format!("`{line}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        ),
        None => format!(
            "Remove line {} (`{}`) of {}.",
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
    // Reuse existing repair lines at the end, where their order takes effect.
    // This also repairs a short block left by an earlier init without duplicates.
    let mut text = original
        .split_inclusive('\n')
        .filter(|line| !lines.contains(&line.trim_end_matches('\n').trim_end_matches('\r')))
        .collect::<String>();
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
        // scratch: allow: production code; Simulation removes its own folder on drop.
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

    fn repo(rule: &str) -> crate::testutil::Scratch {
        let top = crate::testutil::temp_dir("run-documents");
        for args in [
            &["init", "--quiet", "--initial-branch=master"][..],
            &["config", "core.excludesFile", "empty-excludes"],
        ] {
            crate::testutil::git(&top, args).unwrap();
        }
        fs::write(top.join("empty-excludes"), "").unwrap();
        fs::write(top.join(".gitignore"), rule).unwrap();
        top
    }

    #[test]
    fn repair_block_is_idempotent_and_keeps_crlf() {
        let original = ".adlc/\r\n!/.adlc/changes/\r\n# keep\r\n";
        let once = append(original, LONG);
        assert_eq!(
            once,
            ".adlc/\r\n# keep\r\n!/.adlc/\r\n/.adlc/*\r\n!/.adlc/changes/\r\n!/.adlc/changes/**\r\n"
        );
        assert_eq!(append(&once, LONG), once);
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

    #[test]
    fn advice_only_requests_committing_repository_ignore_files() {
        let top = crate::testutil::temp_dir("ignore-advice");
        for file in [
            ".git/info/exclude".to_owned(),
            "../global-ignore".to_owned(),
            top.parent()
                .unwrap()
                .join("global-ignore")
                .display()
                .to_string(),
        ] {
            let record = format!("{file}\0{}\0*\0ignored-path\0", 1);
            let mut ignored = deciding_rule(&top, record.as_bytes()).unwrap();
            assert!(!fix_text(&ignored).contains("commit"));
            let next = start_fix_text(&ignored);
            assert!(!next.to_ascii_lowercase().contains("commit"), "{next}");
            assert!(next.contains("call start again"), "{next}");
            ignored.lines = Some(SHORT);
            let next = start_fix_text(&ignored);
            assert!(next.contains("Commit .gitignore"), "{next}");
            assert!(!next.contains(&format!("Commit {file}")), "{next}");
        }
        let record = format!(".adlc/.gitignore\0{}\0*\0ignored-path\0", 1);
        let ignored = deciding_rule(&top, record.as_bytes()).unwrap();
        assert!(!fix_text(&ignored).contains("start"));
        assert!(
            start_fix_text(&ignored).contains("Commit .adlc/.gitignore, then call start again.")
        );
    }
}
