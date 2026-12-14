//! Ref answers kept for one read phase of a request.
//!
//! A ref read inside a request keeps its answer, keyed by the repository and the exact ref
//! text, until the read phase ends. The answers drop when the request's thread starts or
//! ends a git command that can change refs, at each check boundary, and when the request
//! ends. A ref that another process or thread moves inside one read phase is not seen
//! until then. Like the rest of the request memo, the answers belong to one thread.
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The answer for each repository and exact ref text.
type Kept = HashMap<(PathBuf, String), Option<String>>;

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::new(HashMap::new());
}

/// Git subcommands that never change a ref. Any other subcommand counts as a ref change.
const READS: &[&str] = &[
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-ref-format",
    "commit-tree",
    "config",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "hash-object",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "mktree",
    "patch-id",
    "rev-list",
    "rev-parse",
    "show",
    "show-ref",
    "status",
    "var",
    "version",
];

/// Global options of git that take the next argument as their value.
const VALUED: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
];

/// Whether git with `args` can change a ref. Only a known read form cannot.
fn changes_refs<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> bool {
    let mut args = args.into_iter().map(|arg| arg.to_str());
    let subcommand = loop {
        match args.next() {
            None => return false,
            Some(None) => return true,
            Some(Some(arg)) if VALUED.contains(&arg) => {
                args.next();
            }
            Some(Some(arg)) if arg.starts_with('-') => {}
            Some(Some(arg)) => break arg,
        }
    };
    if READS.contains(&subcommand) {
        return false;
    }
    // `remote` alone, `remote -v` and `remote get-url` list. Other forms can write.
    if subcommand == "remote" {
        let rest: Vec<_> = args.collect();
        return !matches!(
            rest.as_slice(),
            [] | [Some("-v" | "--verbose")] | [Some("get-url"), ..]
        );
    }
    true
}

/// Drop this thread's kept ref answers.
pub(crate) fn clear() {
    KEPT.with_borrow_mut(HashMap::clear);
}

/// Marks a git command that this thread runs. When `command` can change refs, every kept
/// ref answer drops now and again when the returned guard drops, after the command ends.
/// Every runner of git in the core calls this, so a ref answer never outlives a change that
/// the request makes.
#[must_use = "keep the guard until the git command ends"]
pub fn git_runs(command: &Command) -> GitRun {
    let changes = changes_refs(command.get_args());
    if changes {
        clear();
    }
    GitRun(changes)
}

/// Drops the kept ref answers when a ref-changing git command ends.
pub struct GitRun(bool);

impl Drop for GitRun {
    fn drop(&mut self) {
        if self.0 {
            clear();
        }
    }
}

/// The kept answer for `reference` in `repo`, if this read phase has one.
pub(crate) fn kept(repo: &Path, reference: &str) -> Option<Option<String>> {
    if !crate::memo::active() {
        return None;
    }
    KEPT.with_borrow(|kept| {
        kept.get(&(repo.to_path_buf(), reference.to_string()))
            .cloned()
    })
}

/// Keep `answer` for `reference` in `repo` for the rest of the read phase.
pub(crate) fn keep(repo: &Path, reference: &str, answer: Option<String>) {
    if crate::memo::active() {
        KEPT.with_borrow_mut(|kept| {
            kept.insert((repo.to_path_buf(), reference.to_string()), answer)
        });
    }
}

/// Reads `reference` in `repo` with `read`, or returns the answer that this read phase
/// already has. `read` runs git. A failure is never kept. Outside a request, `read` runs
/// on every call.
pub fn reuse_ref<E>(
    repo: &Path,
    reference: &str,
    read: impl FnOnce() -> Result<Option<String>, E>,
) -> Result<Option<String>, E> {
    if let Some(answer) = kept(repo, reference) {
        return Ok(answer);
    }
    let answer = read()?;
    keep(repo, reference, answer.clone());
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_read_forms_keep_ref_answers() {
        let cases: &[(&[&str], bool)] = &[
            (&["rev-parse", "--verify", "HEAD"], false),
            (
                &["-c", "core.fsmonitor=false", "status", "--porcelain"],
                false,
            ),
            (&["-C", "elsewhere", "for-each-ref", "refs/adlc"], false),
            (&["--literal-pathspecs", "ls-tree", "-z", "HEAD"], false),
            (&["--git-dir", "x", "cat-file", "-t", "HEAD"], false),
            (&["remote"], false),
            (&["remote", "-v"], false),
            (&["remote", "get-url", "--push", "origin"], false),
            (&["--version"], false),
            (&[], false),
            (&["update-ref", "refs/adlc/cert/x", "a"], true),
            (&["-c", "rev-parse", "commit", "-m", "x"], true),
            (&["commit", "-m", "x"], true),
            (&["fetch", "origin"], true),
            (&["push", "origin"], true),
            (&["checkout", "main"], true),
            (&["symbolic-ref", "HEAD", "refs/heads/x"], true),
            (&["remote", "set-head", "origin", "--auto"], true),
            (&["worktree", "add", "x"], true),
            (&["an-alias"], true),
            (&["-c"], false),
        ];
        for (args, expected) in cases {
            assert_eq!(
                changes_refs(args.iter().map(OsStr::new)),
                *expected,
                "{args:?}"
            );
        }
    }

    /// A command with git's arguments that is never started: `git_runs` reads only the
    /// arguments, so the program name does not matter.
    fn unstarted(args: &[&str]) -> Command {
        let mut command = Command::new("synthetic-never-started");
        command.args(args);
        command
    }

    #[test]
    fn ref_answers_last_one_read_phase() {
        let repo = Path::new("synthetic");
        let reads = std::cell::Cell::new(0);
        let read = |answer: Option<&'static str>| {
            let reads = &reads;
            move || {
                reads.set(reads.get() + 1);
                Ok::<_, ()>(answer.map(str::to_string))
            }
        };
        reuse_ref(repo, "HEAD", read(Some("a"))).unwrap();
        reuse_ref(repo, "HEAD", read(Some("a"))).unwrap();
        assert_eq!(reads.get(), 2, "outside a request every read runs");
        crate::reuse_object_reads(|| {
            reads.set(0);
            assert!(reuse_ref(repo, "HEAD", || Err::<Option<String>, _>(())).is_err());
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("a"))),
                Ok(Some("a".into()))
            );
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("b"))),
                Ok(Some("a".into()))
            );
            assert_eq!(reads.get(), 1, "a failure is not kept; a success is");
            assert_eq!(reuse_ref(repo, "refs/x", read(None)), Ok(None));
            assert_eq!(reuse_ref(repo, "refs/x", read(Some("c"))), Ok(None));
            assert_eq!(reuse_ref(Path::new("other"), "HEAD", read(None)), Ok(None));
            assert_eq!(
                reuse_ref(repo, "HEAD^{commit}", read(Some("d"))),
                Ok(Some("d".into()))
            );
            assert_eq!(
                reads.get(),
                4,
                "the key is the repository and the exact ref text"
            );
            drop(git_runs(&unstarted(&["update-ref", "refs/x", "e"])));
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("e"))),
                Ok(Some("e".into()))
            );
            assert_eq!(
                reads.get(),
                5,
                "a ref-changing git command drops the answers"
            );
            drop(git_runs(&unstarted(&["for-each-ref"])));
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("f"))),
                Ok(Some("e".into()))
            );
            crate::check_boundary(|| {
                assert_eq!(
                    reuse_ref(repo, "HEAD", read(Some("g"))),
                    Ok(Some("g".into()))
                );
            });
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("h"))),
                Ok(Some("h".into()))
            );
            assert_eq!(reads.get(), 7, "each check boundary drops the answers");
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    crate::reuse_object_reads(|| {
                        let other = || Ok::<_, ()>(Some("i".to_string()));
                        assert_eq!(reuse_ref(repo, "HEAD", other), Ok(Some("i".into())));
                    });
                });
            });
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("j"))),
                Ok(Some("h".into()))
            );
            assert_eq!(reads.get(), 7, "each thread keeps its own answers");
        });
        crate::reuse_object_reads(|| {
            assert_eq!(
                reuse_ref(repo, "HEAD", read(Some("k"))),
                Ok(Some("k".into()))
            );
        });
        assert_eq!(reads.get(), 8, "each request reads again");
    }
}
