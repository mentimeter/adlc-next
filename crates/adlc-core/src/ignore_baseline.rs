//! Untracked ignore files that exist when a run starts, and the files they hide (#509).
//!
//! An untracked ignore file counts as a change, even when it ignores itself, so an agent
//! cannot hide work with one (§9.2). A harness can write such a file before any run, for
//! example OpenCode's `.opencode/.gitignore`. `start` saves each untracked ignore file and
//! every file it hides, with a content hash. A later clean check exempts a saved ignore
//! file only while its bytes are unchanged, and still counts each file it hides that is
//! new or changed since start.
//!
//! The owner can also hide files with clone-local sources: `.git/info/exclude` or
//! `core.excludesFile`. These sources cannot exempt a change either. So `start` also saves
//! each untracked file that only such a source hides, with its hash. A later clean check
//! exempts it only while its hash is unchanged. It never reads the local sources again, so
//! a rule added after start hides nothing. Run files under `.adlc/changes/` are never saved.

use crate::{git::Repo, refusal::Refusal, state};
use adlc_evidence::GitReader;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;

pub(crate) const FILE: &str = "ignore-baseline.json";
const SCHEMA: &str = "adlc.ignore-baseline/1";
/// Every clean check hashes the hidden files again, so a larger set refuses.
const LIMIT: usize = 20_000;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Baseline {
    schema: String,
    ignore_files: BTreeMap<String, String>,
    hidden: BTreeMap<String, String>,
    /// Untracked files that only a clone-local source hides. A core that does not know
    /// this field cannot read the file, and so uses the strict rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    local_ignored: BTreeMap<String, LocalFile>,
    /// Locally hidden paths that `start` does not accept, with their source. Only a
    /// refusal message uses them.
    #[serde(skip)]
    refused_local: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalFile {
    /// `.git/info/exclude` or `core.excludesFile`.
    source: String,
    hash: String,
}

const INFO_EXCLUDE: &str = ".git/info/exclude";
const EXCLUDES_FILE: &str = "core.excludesFile";
const RUN_FILES: &str = ".adlc/changes/";

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

fn is_ignore_file(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(".gitignore"))
}

/// Run files under `.adlc/changes/` are never exempt (§9.2).
fn is_run_file(path: &str) -> bool {
    path.get(..RUN_FILES.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(RUN_FILES))
}

/// The baseline a clean check uses: the current files at `start`, the saved file of
/// this branch's open run later, or `None`, which exempts nothing.
pub(crate) fn for_step(repo: &Repo, step: &str) -> Result<Option<Baseline>, Refusal> {
    if step == "start" {
        return current(repo).map(Some);
    }
    let Some(run) = repo
        .branch
        .as_deref()
        .and_then(|branch| state::find_run(&repo.common_dir, branch))
        .filter(|run| run.status == state::RunStatus::Open)
    else {
        return Ok(None);
    };
    // A missing or unreadable file exempts nothing, which is the strict rule.
    let path = state::run_dir(&repo.common_dir, &run.run).join(FILE);
    Ok(std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Baseline>(&bytes).ok())
        .filter(|baseline| baseline.schema == SCHEMA))
}

/// Saves the baseline in a new run folder. A tree without untracked ignore files and
/// without locally hidden files writes nothing.
pub(crate) fn save(dir: &Path, baseline: &Baseline) -> Result<(), Refusal> {
    if baseline.ignore_files.is_empty() && baseline.local_ignored.is_empty() {
        return Ok(());
    }
    let path = dir.join(FILE);
    let bytes = serde_json::to_vec_pretty(baseline).expect("a baseline is plain JSON");
    std::fs::write(&path, bytes).map_err(|error| {
        Refusal::new(
            "state-io",
            format!(
                "Could not write the run state at {}: {error}.",
                path.display()
            ),
            "Check that the folder is writable and the disk is not full, then repeat the request.",
        )
    })
}

pub(crate) fn current(repo: &Repo) -> Result<Baseline, Refusal> {
    let reader = GitReader::open(&repo.top).map_err(failure)?;
    let mut ignore_files = BTreeMap::new();
    let mut others = Vec::new();
    for path in reader.untracked().map_err(failure)? {
        if is_ignore_file(&path) {
            let digest = digest(&repo.top, &path)?;
            ignore_files.insert(path, digest);
        } else {
            others.push(path);
        }
    }
    let sources: BTreeSet<String> = ignore_files.keys().cloned().collect();
    let hidden = hidden(&reader, &repo.top, &sources)?;
    let mut accepted = BTreeMap::new();
    let mut refused_local = BTreeMap::new();
    for (path, source) in local_sources(repo, &others)? {
        // A folder entry is a nested repository; its contents cannot be hashed here.
        if is_run_file(&path) || path.ends_with('/') {
            refused_local.insert(path, source);
        } else {
            accepted.insert(path, source);
        }
    }
    if hidden.len() + accepted.len() > LIMIT {
        let mut names: Vec<String> = sources.into_iter().collect();
        names.extend(accepted.values().cloned().collect::<BTreeSet<_>>());
        return Err(Refusal::new(
            "uncommitted-changes",
            format!(
                "Ignore sources hide more than {LIMIT} untracked files, too many to check: {}.",
                names.join(", ")
            ),
            "Ask the owner to move these ignore rules to a committed .gitignore, or to remove the hidden files, then retry.",
        ));
    }
    let mut local_ignored = BTreeMap::new();
    for (path, source) in accepted {
        let hash = digest(&repo.top, &path)?;
        local_ignored.insert(path, LocalFile { source, hash });
    }
    Ok(Baseline {
        schema: SCHEMA.to_owned(),
        hidden,
        ignore_files,
        local_ignored,
        refused_local,
    })
}

/// The `paths` that only a clone-local source hides, with that source's name. This
/// uses the owner's own git settings, like the run-documents check.
fn local_sources(repo: &Repo, paths: &[String]) -> Result<BTreeMap<String, String>, Refusal> {
    let mut out = BTreeMap::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let input: Vec<u8> = paths
        .iter()
        .flat_map(|path| path.bytes().chain([0]))
        .collect();
    let output = crate::git::git_input(
        &repo.top,
        &[
            "-c",
            "core.fsmonitor=false",
            "check-ignore",
            "--no-index",
            "-v",
            "-z",
            "--stdin",
        ],
        &input,
    )?;
    // check-ignore exits 1 when it matched nothing.
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Ok(out),
        _ => {
            return Err(Refusal::new(
                "evidence",
                format!(
                    "Cannot check the local ignore rules: {}.",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error, then retry.",
            ));
        }
    }
    let info_exclude = repo.common_dir.join("info").join("exclude");
    let info_exclude = info_exclude.canonicalize().unwrap_or(info_exclude);
    let mut records = fields(&output.stdout)?;
    records.pop();
    for record in records.chunks_exact(4) {
        let (source, pattern, path) = (&record[0], &record[2], &record[3]);
        // A matching negation means git does not hide the path.
        if source.is_empty() || pattern.starts_with('!') {
            continue;
        }
        let file = repo.top.join(source);
        let label = if source == INFO_EXCLUDE
            || file.canonicalize().is_ok_and(|file| file == info_exclude)
        {
            INFO_EXCLUDE
        } else if Path::new(source).is_relative()
            && is_ignore_file(source)
            && !source.split('/').any(|part| part == "..")
        {
            // A per-directory ignore file would already hide the path from the
            // untracked listing. Stay strict.
            continue;
        } else {
            EXCLUDES_FILE
        };
        out.insert(path.clone(), label.to_owned());
    }
    Ok(out)
}

impl Baseline {
    /// A start repair must not commit an untracked root ignore file as its own work.
    pub(crate) fn exclude_root_ignore(&mut self) {
        self.ignore_files.remove(".gitignore");
    }

    /// The notice for the start reply that names the locally hidden files `start`
    /// accepted, or `None` when there are none.
    pub(crate) fn local_notice(&self) -> Option<String> {
        if self.local_ignored.is_empty() {
            return None;
        }
        let sources: Vec<&str> = self
            .local_ignored
            .values()
            .map(|file| file.source.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let paths: Vec<&str> = self.local_ignored.keys().map(String::as_str).collect();
        Some(format!(
            "Start accepted untracked files that only {} hides: {}. A later step counts each of them that changes.",
            sources.join(" or "),
            crate::statements::list_paths(&paths)
        ))
    }

    /// Says why a listed path is a change when only a local source hides it.
    pub(crate) fn explain(&self, path: &str) -> String {
        if let Some(file) = self.local_ignored.get(path) {
            format!(
                "{path} (changed since start; ignored only by {})",
                file.source
            )
        } else if let Some(source) = self.refused_local.get(path) {
            format!("{path} (ignored only by {source})")
        } else {
            path.to_owned()
        }
    }

    /// Drops saved, unchanged ignore files and locally hidden files from `untracked`.
    /// Adds to `changed` each file the ignore files hide that is new or changed since
    /// start.
    pub(crate) fn apply(
        &self,
        reader: &GitReader,
        top: &Path,
        untracked: &mut Vec<String>,
        changed: &mut Vec<String>,
    ) -> Result<(), Refusal> {
        let mut exempt = BTreeSet::new();
        let mut local = BTreeSet::new();
        for path in untracked.iter() {
            if is_ignore_file(path) {
                if let Some(saved) = self.ignore_files.get(path)
                    && *saved == digest(top, path)?
                {
                    exempt.insert(path.clone());
                }
            } else if let Some(saved) = self.local_ignored.get(path)
                && !is_run_file(path)
                && saved.hash == digest(top, path)?
            {
                local.insert(path.clone());
            }
        }
        untracked.retain(|path| !exempt.contains(path) && !local.contains(path));
        if exempt.is_empty() {
            return Ok(());
        }
        for (path, now) in hidden(reader, top, &exempt)? {
            if self.hidden.get(&path) != Some(&now) {
                changed.push(path);
            }
        }
        Ok(())
    }
}

/// The untracked files that `sources` hide, with their hashes.
fn hidden(
    reader: &GitReader,
    top: &Path,
    sources: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut out = BTreeMap::new();
    if sources.is_empty() {
        return Ok(out);
    }
    let listing = |extra: &[&str]| -> Result<Vec<String>, Refusal> {
        let mut args = vec![
            "ls-files",
            "--others",
            "--ignored",
            "-z",
            "--exclude-per-directory=.gitignore",
        ];
        args.extend(extra);
        Ok(fields(&git(reader, &args, None)?)?
            .into_iter()
            .filter(|path| !path.is_empty())
            .collect())
    };
    let ignored = listing(&["--directory"])?;
    let input: Vec<u8> = ignored
        .iter()
        .flat_map(|path| path.bytes().chain([0]))
        .collect();
    let matches = git(
        reader,
        &["check-ignore", "-v", "-z", "--non-matching", "--stdin"],
        Some(input),
    )?;
    let mut matches = fields(&matches)?;
    matches.pop();
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for record in matches.chunks_exact(4) {
        let (source, path) = (&record[0], &record[3]);
        // Tracked ignore files, unmatched folders and new untracked ignore files do not
        // hide a change from a saved file. An unexpected source counts, to stay strict.
        let counts = sources.contains(source) || (!source.is_empty() && !is_ignore_file(source));
        if !counts || sources.contains(path) {
            continue;
        }
        if path.ends_with('/') {
            folders.push(path.as_str());
        } else {
            files.push(path.clone());
        }
    }
    if !folders.is_empty() {
        let mut extra = vec!["--"];
        extra.extend(&folders);
        files.extend(
            listing(&extra)?
                .into_iter()
                .filter(|path| !sources.contains(path)),
        );
    }
    if files.len() > LIMIT {
        return Err(Refusal::new(
            "uncommitted-changes",
            format!(
                "Untracked ignore files hide more than {LIMIT} files, too many to check: {}.",
                sources.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
            "Remove the hidden files or the untracked ignore file, then retry.",
        ));
    }
    for path in files {
        let digest = digest(top, &path)?;
        out.insert(path, digest);
    }
    Ok(out)
}

/// NUL-separated fields, keeping empty ones and refusing lossy paths.
fn fields(bytes: &[u8]) -> Result<Vec<String>, Refusal> {
    bytes
        .split(|byte| *byte == 0)
        .map(|field| {
            std::str::from_utf8(field).map(str::to_owned).map_err(|_| {
                Refusal::new(
                    "uncommitted-changes",
                    "Cannot safely check an ignored path or rule that is not UTF-8.",
                    "Rename or remove the path, or repair the ignore rule, then retry.",
                )
            })
        })
        .collect()
}

/// Runs git with the same ignore rules as the untracked-file listing.
fn git(reader: &GitReader, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, Refusal> {
    let unavailable = |error: std::io::Error| {
        Refusal::new(
            "evidence",
            format!("Cannot run git: {error}."),
            "Install git and put it on PATH, then retry.",
        )
    };
    let mut command = if args[0] == "check-ignore" {
        reader.check_ignore_command()
    } else {
        reader.command()
    };
    command
        .args([
            "-c",
            if cfg!(windows) {
                "core.excludesFile=NUL"
            } else {
                "core.excludesFile=/dev/null"
            },
            "-c",
            "core.ignoreCase=false",
        ])
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = if adlc_evidence::git_deadline().is_some() {
        adlc_evidence::git_output(&mut command, input.as_deref().unwrap_or_default())
            .map_err(unavailable)?
    } else {
        let mut child = command.spawn().map_err(unavailable)?;
        // Write from a thread so that a full stdout pipe cannot block the input.
        let writer = input.and_then(|bytes| {
            let mut stdin = child.stdin.take()?;
            Some(std::thread::spawn(move || stdin.write_all(&bytes)))
        });
        let output = child.wait_with_output().map_err(unavailable)?;
        if let Some(writer) = writer {
            writer
                .join()
                .expect("the git input thread does not panic")
                .map_err(unavailable)?;
        }
        output
    };
    // check-ignore exits 1 when it matched nothing.
    let matched_nothing = args[0] == "check-ignore" && output.status.code() == Some(1);
    if !output.status.success() && !matched_nothing {
        return Err(Refusal::new(
            "evidence",
            String::from_utf8_lossy(&output.stderr).trim(),
            "Fix the git error, then retry.",
        ));
    }
    Ok(output.stdout)
}

/// Hashes a file's kind, execute bit and bytes, or a link's target.
fn digest(top: &Path, path: &str) -> Result<String, Refusal> {
    let disk = top.join(path);
    let unreadable = |error: std::io::Error| {
        Refusal::new(
            "uncommitted-changes",
            format!("Cannot read {path}: {error}."),
            "Make the file readable or remove it, then retry.",
        )
    };
    let metadata = std::fs::symlink_metadata(&disk).map_err(unreadable)?;
    let mut hash = Sha256::new();
    if metadata.file_type().is_symlink() {
        hash.update(b"link\0");
        let target = std::fs::read_link(&disk).map_err(unreadable)?;
        hash.update(target.as_os_str().as_encoded_bytes());
    } else if metadata.is_file() {
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        hash.update(if executable { b"exec\0" } else { b"file\0" });
        let mut file = std::fs::File::open(&disk).map_err(unreadable)?;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = match file.read(&mut buffer) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                other => other.map_err(unreadable)?,
            };
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
    } else {
        hash.update(b"other\0");
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Deletes the scratch repository when a test ends.
    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A committed root ignore file, plus OpenCode's own untracked one with the
    /// files it hides.
    fn repo() -> (Scratch, Repo) {
        let top = crate::testutil::temp_repo("ignore-baseline");
        let tmp = Scratch(top.clone());
        write(&top, ".gitignore", "*.log\n");
        git_in(&top, &["add", ".gitignore"]);
        git_in(&top, &["commit", "--quiet", "-m", "base"]);
        write(
            &top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\n",
        );
        write(&top, ".opencode/settings.json", "{}\n");
        write(&top, ".opencode/deps/a/lib.txt", "a\n");
        write(&top, "debug.log", "committed rules hide this\n");
        let repo = Repo {
            common_dir: top.join(".git"),
            top,
            branch: Some("master".to_owned()),
        };
        (tmp, repo)
    }

    fn changes(repo: &Repo, baseline: &Baseline) -> Vec<String> {
        let reader = GitReader::open(&repo.top).unwrap();
        let mut untracked = reader.untracked().unwrap();
        let mut changed = Vec::new();
        baseline
            .apply(&reader, &repo.top, &mut untracked, &mut changed)
            .unwrap();
        changed.extend(untracked);
        changed.sort();
        changed
    }

    #[test]
    fn start_saves_the_ignore_file_and_the_files_it_hides_but_not_committed_ignores() {
        let (_tmp, repo) = repo();
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.ignore_files.keys().collect::<Vec<_>>(),
            [".opencode/.gitignore"]
        );
        assert_eq!(
            baseline.hidden.keys().collect::<Vec<_>>(),
            [".opencode/deps/a/lib.txt", ".opencode/settings.json"]
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
    }

    #[test]
    fn a_change_after_start_still_counts() {
        type Change = fn(&Path);
        let cases: [(&str, Change); 5] = [
            (".opencode/settings.json", |top| {
                write(top, ".opencode/settings.json", "{\"edited\":1}\n")
            }),
            (".opencode/deps/b.txt", |top| {
                write(top, ".opencode/deps/b.txt", "new\n")
            }),
            (".opencode/.gitignore", |top| {
                write(
                    top,
                    ".opencode/.gitignore",
                    "deps\nsettings.json\n.gitignore\nsrc\n",
                )
            }),
            ("src/.gitignore", |top| {
                write(top, "src/.gitignore", ".gitignore\n")
            }),
            ("notes.txt", |top| {
                write(top, "notes.txt", "plain untracked file\n")
            }),
        ];
        for (expected, change) in cases {
            let (_tmp, repo) = repo();
            let baseline = current(&repo).unwrap();
            change(&repo.top);
            assert!(
                changes(&repo, &baseline)
                    .iter()
                    .any(|path| path == expected),
                "{expected}: {:?}",
                changes(&repo, &baseline)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_execute_bit_on_a_hidden_file_counts() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, repo) = repo();
        let baseline = current(&repo).unwrap();
        let path = repo.top.join(".opencode/settings.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(changes(&repo, &baseline), [".opencode/settings.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_ignored_directory_refuses_instead_of_checking_an_alias() {
        use std::os::unix::ffi::OsStringExt;
        let (_tmp, repo) = repo();
        write(&repo.top, ".opencode/.gitignore", ".gitignore\n*/\n");
        let baseline = current(&repo).unwrap();
        let invalid = repo
            .top
            .join(".opencode")
            .join(std::ffi::OsString::from_vec(vec![0xff]));
        if let Err(error) = std::fs::create_dir_all(&invalid) {
            // APFS rejects byte names that are not UTF-8. The byte parser test
            // below still exercises the fail-closed path on those filesystems.
            #[cfg(target_os = "macos")]
            if error.raw_os_error() == Some(92) {
                assert!(fields(b"directory/\xff/\0").is_err());
                eprintln!(
                    "This filesystem rejects non-UTF-8 names; checked the raw Git fields instead."
                );
                return;
            }
            panic!("cannot create synthetic path: {error}");
        }
        std::fs::write(invalid.join("new.txt"), "new\n").unwrap();
        write(&repo.top, ".opencode/�/different.txt", "alias\n");
        let reader = GitReader::open(&repo.top).unwrap();
        let mut untracked = reader.untracked().unwrap();
        let error = baseline
            .apply(&reader, &repo.top, &mut untracked, &mut Vec::new())
            .unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("not UTF-8"), "{error:?}");
    }

    #[test]
    fn non_utf8_git_fields_refuse_before_they_can_be_reused_as_paths() {
        let error = fields(b"directory/\xff/\0").unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("not UTF-8"), "{error:?}");
    }

    #[test]
    fn streamed_file_digest_matches_the_original_hash_for_multiple_sizes() {
        let (_tmp, repo) = repo();
        let path = repo.top.join("digest-fixture");
        for size in [0, 1, 65_535, 65_536, 65_537, 131_079] {
            let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            std::fs::write(&path, &bytes).unwrap();
            let mut expected = Sha256::new();
            expected.update(b"file\0");
            expected.update(&bytes);
            assert_eq!(
                digest(&repo.top, "digest-fixture").unwrap(),
                format!("{:x}", expected.finalize())
            );
        }
    }

    #[test]
    fn start_saves_files_that_only_a_local_source_hides_and_later_checks_count_changes() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/info/exclude", "bin/x.mjs\n");
        write(&repo.top, "bin/x.mjs", "owner tool\n");
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.local_ignored.get("bin/x.mjs").map(|f| &f.source),
            Some(&INFO_EXCLUDE.to_owned())
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
        assert!(
            baseline
                .local_notice()
                .unwrap()
                .contains(".git/info/exclude hides: bin/x.mjs."),
            "{:?}",
            baseline.local_notice()
        );
        // A rule added after start hides nothing.
        write(&repo.top, ".git/info/exclude", "bin/x.mjs\nbin/y.mjs\n");
        write(&repo.top, "bin/y.mjs", "agent file\n");
        assert_eq!(changes(&repo, &baseline), ["bin/y.mjs"]);
        std::fs::remove_file(repo.top.join("bin/y.mjs")).unwrap();
        write(&repo.top, "bin/x.mjs", "edited\n");
        assert_eq!(changes(&repo, &baseline), ["bin/x.mjs"]);
        assert_eq!(
            baseline.explain("bin/x.mjs"),
            "bin/x.mjs (changed since start; ignored only by .git/info/exclude)"
        );
    }

    #[test]
    fn a_configured_excludes_file_is_named_as_the_source() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/local-ignore", "scratch.txt\n");
        git_in(
            &repo.top,
            &["config", "core.excludesFile", ".git/local-ignore"],
        );
        write(&repo.top, "scratch.txt", "owner notes\n");
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.local_ignored.get("scratch.txt").map(|f| &f.source),
            Some(&EXCLUDES_FILE.to_owned())
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
    }

    #[test]
    fn run_files_and_negated_paths_are_never_saved() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/info/exclude", ".adlc/\nkept.txt\n");
        write(&repo.top, ".adlc/changes/old/spec.md", "old run\n");
        write(&repo.top, "src/.gitignore", "!kept.txt\n.gitignore\n");
        write(&repo.top, "src/kept.txt", "visible\n");
        let baseline = current(&repo).unwrap();
        assert!(baseline.local_ignored.is_empty(), "{baseline:?}");
        assert_eq!(
            baseline.explain(".adlc/changes/old/spec.md"),
            ".adlc/changes/old/spec.md (ignored only by .git/info/exclude)"
        );
        assert!(
            changes(&repo, &baseline)
                .iter()
                .any(|path| path == ".adlc/changes/old/spec.md"),
            "{:?}",
            changes(&repo, &baseline)
        );
    }

    #[test]
    fn a_saved_baseline_keeps_local_files_and_reads_older_files() {
        let (_tmp, repo) = repo();
        std::fs::remove_file(repo.top.join(".opencode/.gitignore")).unwrap();
        write(&repo.top, ".git/info/exclude", ".opencode/\n");
        let baseline = current(&repo).unwrap();
        assert!(baseline.ignore_files.is_empty());
        let dir = repo.top.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &baseline).unwrap();
        let saved: Baseline =
            serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(saved, baseline);
        let older = format!(r#"{{"schema":"{SCHEMA}","ignoreFiles":{{}},"hidden":{{}}}}"#);
        let older: Baseline = serde_json::from_str(&older).unwrap();
        assert!(older.local_ignored.is_empty());
    }

    #[test]
    fn a_run_without_a_saved_baseline_exempts_nothing() {
        let (_tmp, repo) = repo();
        assert_eq!(for_step(&repo, "build").unwrap(), None);
    }
}
