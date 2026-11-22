//! Untracked ignore files that exist when a run starts, and the files they hide (#509).
//!
//! An untracked ignore file counts as a change, even when it ignores itself, so an agent
//! cannot hide work with one (§9.2). A harness can write such a file before any run, for
//! example OpenCode's `.opencode/.gitignore`. `start` saves each untracked ignore file and
//! every file it hides, with a content hash. A later clean check exempts a saved ignore
//! file only while its bytes are unchanged, and still counts each file it hides that is
//! new or changed since start.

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
}

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

fn is_ignore_file(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(".gitignore"))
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

/// Saves the baseline in a new run folder. A tree without untracked ignore files
/// writes nothing.
pub(crate) fn save(dir: &Path, baseline: &Baseline) -> Result<(), Refusal> {
    if baseline.ignore_files.is_empty() {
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
    for path in reader.untracked().map_err(failure)? {
        if is_ignore_file(&path) {
            let digest = digest(&repo.top, &path)?;
            ignore_files.insert(path, digest);
        }
    }
    let sources = ignore_files.keys().cloned().collect();
    Ok(Baseline {
        schema: SCHEMA.to_owned(),
        hidden: hidden(&reader, &repo.top, &sources)?,
        ignore_files,
    })
}

impl Baseline {
    /// A start repair must not commit an untracked root ignore file as its own work.
    pub(crate) fn exclude_root_ignore(&mut self) {
        self.ignore_files.remove(".gitignore");
    }

    /// Drops saved, unchanged ignore files from `untracked`. Adds to `changed` each
    /// file they hide that is new or changed since start.
    pub(crate) fn apply(
        &self,
        reader: &GitReader,
        top: &Path,
        untracked: &mut Vec<String>,
        changed: &mut Vec<String>,
    ) -> Result<(), Refusal> {
        let mut exempt = BTreeSet::new();
        for path in untracked.iter() {
            if is_ignore_file(path)
                && let Some(saved) = self.ignore_files.get(path)
                && *saved == digest(top, path)?
            {
                exempt.insert(path.clone());
            }
        }
        if exempt.is_empty() {
            return Ok(());
        }
        untracked.retain(|path| !exempt.contains(path));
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
    fn a_run_without_a_saved_baseline_exempts_nothing() {
        let (_tmp, repo) = repo();
        assert_eq!(for_step(&repo, "build").unwrap(), None);
    }
}
