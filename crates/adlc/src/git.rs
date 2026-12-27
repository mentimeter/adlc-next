//! Finding the repository, its shared git folder and the current branch.

use crate::refusal::Refusal;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Where a request runs. Looked up on every request.
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    /// The root of the working tree: checks run here.
    pub top: PathBuf,
    /// The git folder shared by all worktrees: run state lives here.
    pub common_dir: PathBuf,
    /// The current branch; `None` on a detached HEAD.
    pub branch: Option<String>,
}

/// Finds the repository that holds `cwd`. Refuses `no-repo` outside one.
///
/// The top folder is the nearest folder with a `.git` entry. A `core.worktree` in clone
/// config does not move it. Git comes from the trusted lookup and runs with clone
/// programs turned off. It starts one git process, and a second one only when the `HEAD`
/// file is not a plain link to a branch or a commit id. Inside a request, the first lookup
/// of a top folder starts the git process; later lookups reuse its answer, which also
/// names the object format for the request's other reads.
pub fn discover(cwd: &Path) -> Result<Repo, Refusal> {
    let top = checkout_top(cwd)?;
    let out = adlc_evidence::reuse_layout(&top, || {
        trusted(
            &top,
            cwd,
            &[
                "rev-parse",
                "--show-toplevel",
                "--git-common-dir",
                "--absolute-git-dir",
                "--show-object-format",
            ],
        )
    })?;
    let mut lines = out.lines();
    let (Some(shown), Some(common), Some(git_dir), Some(format)) =
        (lines.next(), lines.next(), lines.next(), lines.next())
    else {
        return Err(no_repo(cwd, "git printed an unexpected answer"));
    };
    adlc_evidence::note_object_format(&top, format);
    // `GIT_WORK_TREE` pins the top, so git must report the same folder.
    if Path::new(shown).canonicalize().ok() != top.canonicalize().ok() {
        return Err(no_repo(cwd, "git reported a different top folder"));
    }
    // The shared git folder may be relative to where git ran.
    // Capture a stable path before a step can move the caller's directory.
    let common_dir = plain_path(
        top.join(common)
            .canonicalize()
            .map_err(|e| no_repo(cwd, &format!("cannot resolve the shared git folder: {e}")))?,
    );
    let branch = match branch_from_head_file(&native_path(git_dir)) {
        Some(branch) => branch,
        // `symbolic-ref` works before the first commit; it fails on a detached HEAD.
        None => trusted(&top, cwd, &["symbolic-ref", "--short", "-q", "HEAD"])
            .ok()
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty()),
    };
    Ok(Repo {
        top,
        common_dir,
        branch,
    })
}

/// The current branch, read from the `HEAD` file in the worktree's git folder without a git
/// process. `Some(None)` is a detached HEAD.
///
/// `None` means that git must read it: the file is not a plain file that holds a link to a branch
/// or a commit id. Examples are the reftable ref store, which keeps `refs/heads/.invalid` in the
/// file, and a `HEAD` that is a symbolic link.
fn branch_from_head_file(git_dir: &Path) -> Option<Option<String>> {
    let head = git_dir.join("HEAD");
    if !head.symlink_metadata().ok()?.file_type().is_file() {
        return None;
    }
    let text = std::fs::read_to_string(head).ok()?;
    let line = text.strip_suffix('\n')?;
    if let Some(name) = line.strip_prefix("ref: refs/heads/") {
        return plain_branch_name(name).then(|| Some(name.to_string()));
    }
    let commit = matches!(line.len(), 40 | 64) && line.bytes().all(|b| b.is_ascii_hexdigit());
    commit.then_some(None)
}

/// Whether `name` is a branch name that git accepts, by the rules of `git check-ref-format`.
/// A name that fails, such as reftable's `.invalid`, goes to git instead.
fn plain_branch_name(name: &str) -> bool {
    !name.is_empty()
        && name != "@"
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|b| b.is_ascii_control() || b" ~^:?*[\\".contains(&b))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

pub fn checkout_top(cwd: &Path) -> Result<PathBuf, Refusal> {
    let here = cwd
        .canonicalize()
        .map_err(|e| no_repo(cwd, &format!("cannot resolve the folder: {e}")))?;
    let Some(top) = here.ancestors().find(|p| p.join(".git").exists()) else {
        return Err(no_repo(cwd, "no folder above it holds a .git entry"));
    };
    if here.strip_prefix(top).is_ok_and(|rest| {
        rest.components().next() == Some(std::path::Component::Normal(".git".as_ref()))
    }) {
        return Err(no_repo(cwd, "it is inside the git folder"));
    }
    Ok(plain_path(top.to_path_buf()))
}

/// Whether `cwd` is outside every git checkout: no folder from it upward has a `.git`
/// entry of any kind, and neither `GIT_DIR` nor `GIT_COMMON_DIR` is set. Any doubt, such
/// as a folder that does not resolve or an unreadable entry, answers `false`.
pub(crate) fn outside_any_checkout(cwd: &Path) -> bool {
    if std::env::var_os("GIT_DIR").is_some() || std::env::var_os("GIT_COMMON_DIR").is_some() {
        return false;
    }
    let Ok(here) = cwd.canonicalize() else {
        return false;
    };
    here.ancestors()
        .all(|dir| match dir.join(".git").symlink_metadata() {
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            Ok(_) => false,
        })
}

/// Run trusted git at `top`. `GIT_WORK_TREE` names the top, so clone config cannot
/// redirect the working tree.
fn trusted(top: &Path, cwd: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(|e| {
        Refusal::new(
            "no-repo",
            format!("{} has no trusted git: {}", cwd.display(), e.message),
            e.next,
        )
    })?;
    command
        .env("GIT_WORK_TREE", top)
        .args(args)
        .stdin(Stdio::null());
    let out = adlc_evidence::git_output(&mut command, &[])
        .map_err(|e| no_repo(cwd, &format!("cannot run git: {e}")))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(no_repo(cwd, why.trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| no_repo(cwd, "git printed a non-UTF-8 path"))
}

/// Git accepts normal Windows drive and UNC paths, not canonicalize's verbatim
/// spellings. Preserve native path bytes and leave device/volume paths alone.
pub(crate) fn plain_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return path;
        };
        let mut plain = match prefix.kind() {
            Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
            Prefix::VerbatimUNC(server, share) => {
                let mut root = std::ffi::OsString::from(r"\\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                PathBuf::from(root)
            }
            _ => return path,
        };
        plain.push(components.as_path());
        plain
    }
    #[cfg(not(windows))]
    {
        path
    }
}

/// A path that git printed, in the spelling of [`plain_path`]. Git for Windows prints `/`
/// separators, such as `D:/a/b`; on Windows they become `\`. On other platforms the text does
/// not change.
pub(crate) fn native_path(text: &str) -> PathBuf {
    #[cfg(windows)]
    {
        plain_path(PathBuf::from(text.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(text)
    }
}

pub(crate) fn git(cwd: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    let out =
        adlc_evidence::git_output(&mut command, &[]).map_err(|e| cannot_run(cwd, args, &e))?;
    if !out.status.success() {
        return Err(git_failed(cwd, args, &out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The worktree of the repository at `top` that has `branch` checked out, if any.
pub(crate) fn checkout_of(top: &Path, branch: &str) -> Result<Option<PathBuf>, Refusal> {
    let listed = git(top, &["worktree", "list", "--porcelain", "-z"])?;
    let wanted = format!("branch refs/heads/{branch}");
    let mut current: Option<&str> = None;
    for field in listed.split('\0') {
        if let Some(path) = field.strip_prefix("worktree ") {
            current = Some(path);
        } else if field == wanted
            && let Some(path) = current
        {
            return Ok(Some(PathBuf::from(path)));
        }
    }
    Ok(None)
}

/// The checkout top of a run's branch when a worktree has it checked out, else `top`.
pub(crate) fn run_checkout(top: &Path, branch: Option<&str>) -> PathBuf {
    branch
        .and_then(|branch| checkout_of(top, branch).ok().flatten())
        .unwrap_or_else(|| top.to_path_buf())
}

/// An object or ref read through the trusted git lookup, as `discover` uses. The caller's
/// environment, global config and replace objects do not apply. Use it for every read that
/// a guard or gate decision depends on. It cannot read working-tree content.
pub(crate) fn git_read(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let out = git_read_raw(top, args)?;
    if !out.status.success() {
        return Err(git_failed(top, args, &out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Like `git_read`, with the raw output and exit status.
pub(crate) fn git_read_raw(top: &Path, args: &[&str]) -> Result<Output, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(|e| {
        Refusal::new(
            "git-failed",
            format!("{} has no trusted git: {}", top.display(), e.message),
            e.next,
        )
    })?;
    command
        .env("GIT_WORK_TREE", top)
        .args(args)
        .stdin(Stdio::null());
    // A read that names its objects by full id runs once per request.
    adlc_evidence::reuse_object_git(top, args, || {
        adlc_evidence::git_output(&mut command, &[]).map_err(|e| cannot_run(top, args, &e))
    })
}

/// Like `git`, retain the caller's git environment, with stdin and raw exit status.
/// A failed command may close stdin before reading it; the runner then returns git's output.
pub(crate) fn git_input(cwd: &Path, args: &[&str], input: &[u8]) -> Result<Output, Refusal> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    adlc_evidence::git_output(&mut command, input).map_err(|e| cannot_run(cwd, args, &e))
}

/// The refusal for discovery only: `cwd` is not inside a git working tree.
fn no_repo(cwd: &Path, why: &str) -> Refusal {
    Refusal::new(
        "no-repo",
        format!(
            "{} is not inside a git working tree ({why}).",
            cwd.display()
        ),
        "Run adlc-next inside a git repository, or install git and put it on PATH, then repeat the request.",
    )
}

const RETRY_NEXT: &str = "Fix the git problem that the message names, then repeat the request.";

/// The first line of git's error output that says something, or the exit status.
pub(crate) fn first_error_line(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| match out.status.code() {
            Some(code) => format!("git exited with status {code} and printed no error"),
            None => "git was stopped by a signal and printed no error".to_string(),
        })
}

/// Git ran in a found repository and failed: name git's first error line.
fn git_failed(cwd: &Path, args: &[&str], out: &Output) -> Refusal {
    git_refusal(cwd, args, &first_error_line(out), RETRY_NEXT)
}

/// Git could not start or finish. The error text says why.
fn cannot_run(cwd: &Path, args: &[&str], error: &std::io::Error) -> Refusal {
    if error.kind() == std::io::ErrorKind::TimedOut {
        return git_refusal(
            cwd,
            args,
            &format!("git did not finish before the request deadline: {error}"),
            "Check the repository with git status, then repeat the request.",
        );
    }
    git_refusal(
        cwd,
        args,
        &format!("cannot run git: {error}"),
        "Make sure git runs in this folder (git status), then repeat the request.",
    )
}

fn git_refusal(cwd: &Path, args: &[&str], why: &str, next: &str) -> Refusal {
    // Skip global options and the value that `-c` or `-C` takes.
    let mut verb = "command";
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if *arg == "-c" || *arg == "-C" {
            rest.next();
        } else if !arg.starts_with('-') {
            verb = arg;
            break;
        }
    }
    let why = why.trim_end_matches('.');
    Refusal::new(
        "git-failed",
        format!("git {verb} failed in {}: {why}.", cwd.display()),
        next,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{temp_dir, temp_repo};

    const READ_CHILD: &str = "ADLC_TEST_GIT_READ_CHILD";

    /// Runs in a child process that a caller started with a hostile git environment.
    /// Without the child variable it does nothing.
    #[test]
    fn git_read_child() {
        let Some(top) = std::env::var_os(READ_CHILD) else {
            return;
        };
        let top = PathBuf::from(top);
        let expected = std::env::var("ADLC_TEST_GIT_READ_HEAD").unwrap();
        assert!(
            git(&top, &["cat-file", "blob", "HEAD:tests/fee.test.ts"]).is_err(),
            "the hostile environment must break plain git"
        );
        let head = git_read(&top, &["rev-parse", "--verify", "HEAD^{commit}"]).unwrap();
        assert_eq!(head.trim(), expected);
        let listing = git_read(&top, &["ls-tree", "-r", "-z", "--name-only", "HEAD"]).unwrap();
        assert!(
            listing.split('\0').any(|path| path == "tests/fee.test.ts"),
            "{listing}"
        );
        let raw = git_read_raw(&top, &["cat-file", "blob", "HEAD:tests/fee.test.ts"]).unwrap();
        assert!(raw.status.success(), "{raw:?}");
        assert_eq!(raw.stdout, b"it('charges a fee')\n");
    }

    #[test]
    fn git_read_ignores_the_callers_git_environment() {
        let repo = temp_repo("git-read-env");
        std::fs::create_dir_all(repo.join("tests")).unwrap();
        std::fs::write(repo.join("tests/fee.test.ts"), "it('charges a fee')\n").unwrap();
        for args in [&["add", "."][..], &["commit", "--quiet", "-m", "base"][..]] {
            crate::testutil::git(&repo, args).unwrap();
        }
        let head = git_read(&repo, &["rev-parse", "HEAD"]).unwrap();
        let empty = temp_dir("git-read-env-objects");
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "git::tests::git_read_child", "--nocapture"])
            .env(READ_CHILD, &*repo)
            .env("ADLC_TEST_GIT_READ_HEAD", head.trim())
            // A caller's environment that points git at other objects and another index.
            .env("GIT_OBJECT_DIRECTORY", &*empty)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", "")
            .env("GIT_INDEX_FILE", empty.join("index"))
            .env("GIT_NAMESPACE", "elsewhere")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(text.contains("1 passed"), "{text}");
    }

    #[test]
    fn only_a_folder_with_no_git_entry_above_is_outside_every_checkout() {
        let repo = temp_repo("git-outside-repo");
        let sub = repo.join("a");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(!outside_any_checkout(&repo));
        assert!(!outside_any_checkout(&sub));
        assert!(!outside_any_checkout(&repo.join("missing")));

        let plain = temp_dir("git-outside-plain");
        if plain
            .canonicalize()
            .unwrap()
            .ancestors()
            .any(|dir| dir.join(".git").symlink_metadata().is_ok())
        {
            // The temp folder itself is inside a checkout; nothing to check.
            return;
        }
        if std::env::var_os("GIT_DIR").is_none() && std::env::var_os("GIT_COMMON_DIR").is_none() {
            assert!(outside_any_checkout(&plain));
        }
        // A `.git` file that names nothing still counts: discovery cannot prove there is no run.
        let odd = plain.join("odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join(".git"), "gitdir: nowhere\n").unwrap();
        assert!(!outside_any_checkout(&odd));
        #[cfg(unix)]
        {
            let dangling = plain.join("dangling");
            std::fs::create_dir_all(&dangling).unwrap();
            std::os::unix::fs::symlink(plain.join("no-such-git"), dangling.join(".git")).unwrap();
            assert!(!outside_any_checkout(&dangling));
        }
    }

    /// Without a request deadline, a batch larger than both pipe buffers still finishes.
    #[test]
    fn git_input_feeds_a_large_batch_without_a_deadline() {
        let repo = temp_repo("git-input-large");
        let input: Vec<u8> = (0..50_000)
            .flat_map(|n: u32| format!("{n:040x}\n").into_bytes())
            .collect();
        let (send, receive) = std::sync::mpsc::channel();
        let top = repo.to_path_buf();
        std::thread::spawn(move || {
            let out = adlc_evidence::with_git_deadline(None, || {
                git_input(&top, &["cat-file", "--batch-check"], &input)
            });
            let _ = send.send(out);
        });
        let out = receive
            .recv_timeout(std::time::Duration::from_secs(120))
            .expect("git_input stalled on a large batch")
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            out.stdout
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .count(),
            50_000
        );
    }

    /// Set in the child test process that counts the git starts of `discover`.
    const DISCOVER_CHILD: &str = "ADLC_TEST_DISCOVER_CHILD";

    /// The git processes that started, as the `GIT_TRACE2_EVENT` file at `trace` shows.
    fn git_starts(trace: &Path) -> usize {
        std::fs::read_to_string(trace)
            .unwrap_or_default()
            .lines()
            .filter(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["event"] == "start"
            })
            .count()
    }

    #[test]
    fn discover_finds_top_common_dir_and_branch() {
        let name = "git::tests::discover_finds_top_common_dir_and_branch";
        if std::env::var_os(DISCOVER_CHILD).is_none() {
            let scratch = temp_dir("git-discover-trace");
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", name, "--nocapture"]);
            adlc_conformance::test_env::isolate_git_config(&mut command);
            let out = command
                .env(DISCOVER_CHILD, "1")
                .env("GIT_TRACE2_EVENT", scratch.join("trace.jsonl"))
                .output()
                .unwrap();
            adlc_conformance::test_env::relay_skips(&out.stderr);
            adlc_conformance::test_env::assert_ran_one_test(&out);
            return;
        }
        let trace = PathBuf::from(std::env::var_os("GIT_TRACE2_EVENT").unwrap());
        let git = |dir: &Path, args: &[&str]| {
            crate::testutil::git(dir, args).unwrap();
        };
        let repo = temp_repo("git-discover");
        let sub = repo.join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();
        let side = temp_dir("git-discover-side");
        let side = side.join("side");
        let reftable = temp_dir("git-discover-reftable");
        let reftable_made = adlc_conformance::test_env::git_in(
            &reftable,
            &[
                "init",
                "--quiet",
                "--ref-format=reftable",
                "--initial-branch=trunk",
            ],
        )
        .is_ok();
        if !reftable_made {
            adlc_conformance::test_env::skip_for_missing_git_feature(
                name,
                "make a repository with the reftable ref store",
            );
        }
        let link_head = || {
            git(&repo, &["checkout", "--quiet", "feat/rows"]);
            let head = repo.join(".git/HEAD");
            std::fs::remove_file(&head).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink("refs/heads/feat/rows", head).unwrap();
        };
        let none = || {};
        let commit_on_a_branch = || {
            git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "Base"]);
            git(&repo, &["checkout", "--quiet", "-b", "feat/rows"]);
        };
        let detach = || git(&repo, &["checkout", "--quiet", "--detach"]);
        let add_worktree = || {
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "-b",
                    "side",
                    side.to_str().unwrap(),
                ],
            )
        };
        /// One discovery: the folder it runs in and what it must find.
        struct Row<'a> {
            row: &'a str,
            runs: bool,
            set_up: &'a dyn Fn(),
            folder: &'a Path,
            top: &'a Path,
            common_dir: PathBuf,
            branch: Option<&'a str>,
            git_starts: usize,
        }
        let rows = [
            Row {
                row: "an unborn branch, from a subfolder",
                runs: true,
                set_up: &none,
                folder: &sub,
                top: &repo,
                common_dir: repo.join(".git"),
                branch: Some("master"),
                git_starts: 1,
            },
            Row {
                row: "a branch with a slash in its name",
                runs: true,
                set_up: &commit_on_a_branch,
                folder: &repo,
                top: &repo,
                common_dir: repo.join(".git"),
                branch: Some("feat/rows"),
                git_starts: 1,
            },
            Row {
                row: "a detached HEAD",
                runs: true,
                set_up: &detach,
                folder: &repo,
                top: &repo,
                common_dir: repo.join(".git"),
                branch: None,
                git_starts: 1,
            },
            Row {
                row: "a linked worktree",
                runs: true,
                set_up: &add_worktree,
                folder: &side,
                top: &side,
                common_dir: repo.join(".git"),
                branch: Some("side"),
                git_starts: 1,
            },
            // Git reads a HEAD that is a symbolic link itself.
            Row {
                row: "a HEAD that is a symbolic link",
                runs: cfg!(unix),
                set_up: &link_head,
                folder: &repo,
                top: &repo,
                common_dir: repo.join(".git"),
                branch: Some("feat/rows"),
                git_starts: 2,
            },
            // The reftable ref store keeps a placeholder in the HEAD file.
            Row {
                row: "the reftable ref store",
                runs: reftable_made,
                set_up: &none,
                folder: &reftable,
                top: &reftable,
                common_dir: reftable.join(".git"),
                branch: Some("trunk"),
                git_starts: 2,
            },
        ];
        for Row {
            row,
            runs,
            set_up,
            folder,
            top,
            common_dir,
            branch,
            git_starts: starts,
        } in rows
        {
            if !runs {
                continue;
            }
            set_up();
            std::fs::write(&trace, "").unwrap();
            let found = discover(folder).unwrap_or_else(|refusal| panic!("{row}: {refusal:?}"));
            assert_eq!(git_starts(&trace), starts, "{row}: git starts");
            assert_eq!(
                found.top.canonicalize().unwrap(),
                top.canonicalize().unwrap(),
                "{row}"
            );
            assert!(
                found.common_dir.is_absolute(),
                "{row}: {:?}",
                found.common_dir
            );
            assert_eq!(
                found.common_dir.canonicalize().unwrap(),
                common_dir.canonicalize().unwrap(),
                "{row}"
            );
            assert_eq!(found.branch.as_deref(), branch, "{row}");
        }
    }

    #[test]
    fn only_a_plain_branch_link_or_commit_id_in_head_skips_git() {
        let dir = temp_dir("git-head-file");
        let id = "0123456789abcdef0123456789abcdef01234567";
        for (row, text, expected) in [
            ("a branch", "ref: refs/heads/main\n", Some(Some("main"))),
            (
                "a nested branch",
                "ref: refs/heads/feat/rows\n",
                Some(Some("feat/rows")),
            ),
            ("a commit id", &format!("{id}\n"), Some(None)),
            ("reftable's placeholder", "ref: refs/heads/.invalid\n", None),
            (
                "a link outside refs/heads",
                "ref: refs/remotes/origin/main\n",
                None,
            ),
            ("no final newline", "ref: refs/heads/main", None),
            ("a second line", "ref: refs/heads/main\nmore\n", None),
            ("a name with a space", "ref: refs/heads/a b\n", None),
            ("a name with two dots", "ref: refs/heads/a..b\n", None),
            ("a lock name", "ref: refs/heads/a.lock\n", None),
            ("a short id", "0123abc\n", None),
        ] {
            std::fs::write(dir.join("HEAD"), text).unwrap();
            assert_eq!(
                branch_from_head_file(&dir),
                expected.map(|branch| branch.map(str::to_string)),
                "{row}"
            );
        }
    }

    #[test]
    fn a_git_failure_after_discovery_names_gits_first_error_line() {
        let repo = temp_repo("git-failed-line");
        let missing = "0000000000000000000000000000000000000001";
        for refusal in [
            git(&repo, &["cat-file", "-e", &format!("{missing}^{{commit}}")]).unwrap_err(),
            git_read(&repo, &["rev-parse", "--verify", "no-such-base^{commit}"]).unwrap_err(),
        ] {
            assert_eq!(refusal.code, "git-failed", "{refusal:?}");
            assert!(
                !refusal.message.contains("not inside a git working tree"),
                "{refusal:?}"
            );
            assert!(refusal.message.contains("fatal:"), "{refusal:?}");
            assert!(!refusal.message.contains('\n'), "{refusal:?}");
            assert!(!refusal.next.contains("install git"), "{refusal:?}");
        }
        let refusal = git_read(
            &repo,
            &["-c", "core.quotepath=off", "rev-parse", "--verify", "x"],
        )
        .unwrap_err();
        assert!(
            refusal.message.starts_with("git rev-parse failed in "),
            "{refusal:?}"
        );
    }

    #[test]
    fn a_git_spawn_error_includes_the_error_text() {
        let gone = temp_dir("git-spawn-error").join("gone");
        let refusal = git(&gone, &["status"]).unwrap_err();
        assert_eq!(refusal.code, "git-failed", "{refusal:?}");
        // The folder is gone, so the spawn fails; the OS error text follows the colon.
        let why = refusal
            .message
            .split("cannot run git: ")
            .nth(1)
            .unwrap_or("");
        assert!(why.trim_end_matches('.').len() > 3, "{refusal:?}");
        let refusal = git_input(&gone, &["hash-object", "--stdin"], b"x").unwrap_err();
        assert!(refusal.message.contains("cannot run git: "), "{refusal:?}");
        let made = cannot_run(&gone, &["status"], &std::io::Error::other("pipe broke"));
        assert!(made.message.contains("pipe broke"), "{made:?}");
    }

    #[test]
    fn an_empty_error_output_names_the_exit_status() {
        let repo = temp_repo("git-failed-status");
        let out = adlc_conformance::test_env::git()
            .args(["diff", "--quiet", "--no-index", "a", "b"])
            .current_dir(&*repo)
            .output()
            .unwrap();
        std::fs::write(repo.join("a"), "1").unwrap();
        std::fs::write(repo.join("b"), "2").unwrap();
        let differ = adlc_conformance::test_env::git()
            .args(["diff", "--quiet", "--no-index", "a", "b"])
            .current_dir(&*repo)
            .output()
            .unwrap();
        assert_eq!(differ.status.code(), Some(1));
        assert_eq!(
            first_error_line(&differ),
            "git exited with status 1 and printed no error"
        );
        assert!(!first_error_line(&out).is_empty());
    }

    #[test]
    fn discover_outside_a_repository_is_refused_no_repo() {
        let dir = temp_dir("git-no-repo");
        let outside = adlc_conformance::test_env::git()
            .args(["rev-parse", "--git-dir"])
            .current_dir(&dir)
            .output()
            .unwrap();
        if outside.status.success() {
            // The temporary folder sits inside a repository on this machine.
            return;
        }
        let refusal = discover(&dir).unwrap_err();
        assert_eq!(refusal.code, "no-repo");
        assert!(!refusal.next.is_empty());
    }

    /// A `git` on PATH inside the checkout, a clone-set `core.worktree` and a clone
    /// fsmonitor neither run nor move the top folder.
    #[cfg(unix)]
    #[test]
    fn discover_ignores_planted_git_and_clone_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let name = "git::tests::discover_ignores_planted_git_and_clone_worktree";
        if let Some(top) = std::env::var_os("ADLC_DISCOVER_PLANTED") {
            let top = PathBuf::from(top);
            let found = discover(&top.join("sub")).unwrap();
            assert_eq!(found.top, top.canonicalize().unwrap());
            assert_eq!(found.common_dir, top.join(".git").canonicalize().unwrap());
            assert_eq!(found.branch.as_deref(), Some("master"));
            assert!(!top.join("planted-git-ran").exists());
            assert!(!top.join("fsmonitor-ran").exists());
            return;
        }
        let repo = temp_repo("git-discover-planted");
        let decoy = temp_dir("git-discover-decoy");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        std::fs::create_dir_all(repo.join("bin")).unwrap();
        for (file, marker) in [
            ("bin/git", "planted-git-ran"),
            ("fsmonitor", "fsmonitor-ran"),
        ] {
            let path = repo.join(file);
            std::fs::write(
                &path,
                format!("#!/bin/sh\n: > '{}'\n", repo.join(marker).display()),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (key, value) in [
            ("core.worktree", decoy.to_str().unwrap()),
            ("core.fsmonitor", repo.join("fsmonitor").to_str().unwrap()),
        ] {
            crate::testutil::git(&repo, &["config", "--local", key, value]).unwrap();
        }
        let path = std::env::join_paths(
            std::iter::once(repo.join("bin"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .current_dir(repo.join("sub"))
            .env("ADLC_DISCOVER_PLANTED", &repo)
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&out);
    }

    #[cfg(windows)]
    #[test]
    fn shared_git_folder_has_no_verbatim_prefix() {
        let path = temp_repo("git-plain-windows-path");
        let repo = discover(&path).unwrap();
        assert!(
            !repo
                .common_dir
                .as_os_str()
                .to_string_lossy()
                .starts_with(r"\\?\")
        );
        let out = adlc_conformance::test_env::git()
            .arg("--git-dir")
            .arg(repo.common_dir)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    #[test]
    fn a_path_that_git_printed_has_the_native_spelling() {
        #[cfg(not(windows))]
        assert_eq!(native_path("/a/b c/d"), PathBuf::from("/a/b c/d"));
        #[cfg(windows)]
        for (input, expected) in [
            ("D:/a/b c/d", r"D:\a\b c\d"),
            (r"D:\a\b", r"D:\a\b"),
            ("//host/share/a", r"\\host\share\a"),
            (r"\\?\D:\a", r"D:\a"),
        ] {
            assert_eq!(native_path(input).as_os_str(), expected, "{input}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn normal_paths_strip_only_drive_and_unc_verbatim_prefixes() {
        for (input, expected) in [
            (r"\\?\C:\sample\.git", r"C:\sample\.git"),
            (
                r"\\?\UNC\host\share\sample\.git",
                r"\\host\share\sample\.git",
            ),
            (
                r"\\?\Volume{synthetic}\sample",
                r"\\?\Volume{synthetic}\sample",
            ),
        ] {
            assert_eq!(plain_path(PathBuf::from(input)), PathBuf::from(expected));
        }
    }
}
