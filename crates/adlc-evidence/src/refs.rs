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

/// The answer of one ref listing for each repository and its exact list of names.
type Listings = HashMap<(PathBuf, Vec<String>), Vec<Option<String>>>;

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::new(HashMap::new());
    /// The kept answers of [`reuse_listing`]. They drop with the other kept answers.
    static LISTINGS: RefCell<Listings> = RefCell::new(HashMap::new());
}

/// Git subcommands that never change a ref. Any other subcommand counts as a ref change.
/// Some of them write only the index or objects, such as `update-index` and `write-tree`.
const READS: &[&str] = &[
    "add",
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
    "grep",
    "hash-object",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "mktree",
    "patch-id",
    "read-tree",
    "rev-list",
    "rev-parse",
    "show",
    "show-ref",
    "status",
    "update-index",
    "var",
    "version",
    "write-tree",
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

/// The arguments of git from its subcommand on, after the global options. Empty without a
/// subcommand. An argument that is not UTF-8 is `None`; one before the subcommand ends the
/// search there.
fn from_subcommand<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> Vec<Option<&'a str>> {
    let mut args = args.into_iter().map(OsStr::to_str).peekable();
    while let Some(Some(arg)) = args.peek() {
        if !arg.starts_with('-') {
            break;
        }
        if VALUED.contains(arg) {
            args.next();
        }
        args.next();
    }
    args.collect()
}

/// Whether git with `args` can change a ref. Only a known read form cannot.
fn changes_refs<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> bool {
    let args = from_subcommand(args);
    let subcommand = match args.first() {
        None => return false,
        Some(None) => return true,
        Some(Some(subcommand)) => *subcommand,
    };
    if READS.contains(&subcommand) {
        return false;
    }
    // `remote` alone, `remote -v` and `remote get-url` list. Other forms can write.
    if subcommand == "remote" {
        return !matches!(
            &args[1..],
            [] | [Some("-v" | "--verbose")] | [Some("get-url"), ..]
        );
    }
    // `symbolic-ref` with one name and only read options prints the target. With a second
    // name, `-d` or `-m` it writes.
    if subcommand == "symbolic-ref" {
        let mut names = 0;
        for arg in &args[1..] {
            match arg {
                Some("-q" | "--quiet" | "--short" | "--no-recurse" | "--recurse") => {}
                Some(name) if !name.starts_with('-') => names += 1,
                _ => return true,
            }
        }
        return names != 1;
    }
    true
}

/// Drop this thread's kept ref answers. The request's object batches, which also answer
/// refs, close with the read phase in [`crate::memo`].
pub(crate) fn clear() {
    forget();
}

/// Drop this thread's kept ref answers, and keep the object batches open. Use it around a ref
/// change that this thread makes: the batches read each ref again for each name.
pub(crate) fn forget() {
    KEPT.with_borrow_mut(HashMap::clear);
    LISTINGS.with_borrow_mut(HashMap::clear);
}

/// Sets `reference` to `oid` in the kept listing after a confirmed update by this thread.
/// Other kept answers drop, because a peeled or symbolic name can depend on the updated ref.
/// A kept listing of another path drops too: the path can name the same repository.
pub(crate) fn updated(repo: &Path, reference: &str, oid: &str) {
    KEPT.with_borrow_mut(|kept| {
        kept.clear();
        if crate::memo::active() {
            kept.insert(
                (repo.to_path_buf(), reference.to_string()),
                Some(oid.to_string()),
            );
        }
    });
    LISTINGS.with_borrow_mut(|listings| {
        listings.retain(|(entry_repo, names), answers| {
            if entry_repo != repo {
                return false;
            }
            for (name, answer) in names.iter().zip(answers.iter_mut()) {
                if name == reference {
                    *answer = Some(oid.to_string());
                }
            }
            true
        });
    });
}

/// Marks a git command that this thread runs. When `command` can change refs, every kept
/// ref answer drops now and again when the returned guard drops, after the command ends.
/// Every runner of git in the core calls this, so a ref answer never outlives a change that
/// the request makes. The ref batches stay open: they read each ref again for each name.
#[must_use = "keep the guard until the git command ends"]
pub fn git_runs(command: &Command) -> GitRun {
    let changes = changes_refs(command.get_args());
    if changes {
        forget();
    }
    GitRun(changes)
}

/// Drops the kept ref answers when a ref-changing git command ends.
pub struct GitRun(bool);

impl Drop for GitRun {
    fn drop(&mut self) {
        if self.0 {
            forget();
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

/// Reads the refs `names` in `repo` together with `read`, or returns the answer that this
/// read phase already has for the same names. `read` runs git. A failure is never kept.
/// Outside a request, `read` runs on every call.
pub(crate) fn reuse_listing<E>(
    repo: &Path,
    names: &[String],
    read: impl FnOnce() -> Result<Vec<Option<String>>, E>,
) -> Result<Vec<Option<String>>, E> {
    if !crate::memo::active() {
        return read();
    }
    let key = (repo.to_path_buf(), names.to_vec());
    if let Some(answer) = LISTINGS.with_borrow(|kept| kept.get(&key).cloned()) {
        return Ok(answer);
    }
    let answer = read()?;
    LISTINGS.with_borrow_mut(|kept| kept.insert(key, answer.clone()));
    Ok(answer)
}

/// The object id that `git rev-parse --verify <name>` prints in `repo`, read with the
/// request's one `git cat-file --batch-command` ([`crate::memo`]), which every object and ref
/// read of the read phase shares. Git reads the ref again for each name, so the batch sees
/// each ref change, also one that this thread makes. It closes at each check boundary and at
/// the end of the request, so a person's check never inherits it.
///
/// `None` means that the caller runs its own `rev-parse --verify`: outside a request, for a
/// name that the batch does not take, when the batch fails, and for each answer that is not
/// an object id. The batch says `missing` both for a ref that does not exist and for a ref
/// that names a missing object, where `rev-parse --verify` prints the id, so only a found
/// object is an answer.
pub fn batched_rev(repo: &Path, name: &str) -> Option<String> {
    batched_ref(repo, name).flatten()
}

/// Like [`batched_rev`], but also answers that `name` names nothing: `Some(None)`. Only a
/// peeled name, such as `HEAD^{commit}`, can name nothing in the batch's answer, because git
/// must read its object to peel it, both in the batch and in `rev-parse --verify`.
pub(crate) fn batched_ref(repo: &Path, name: &str) -> Option<Option<String>> {
    if !crate::memo::active() || !batchable(name) {
        return None;
    }
    match crate::memo::ask_ref(repo, name)? {
        crate::batch::RefAnswer::Found(oid) => Some(Some(oid)),
        crate::batch::RefAnswer::Missing if peeled(name) => Some(None),
        _ => None,
    }
}

/// Environment that changes which repository, objects or refs git reads. A command that sets
/// it, or a core that runs with it, does not take the batch's answer.
const REPOSITORY_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_REPLACE_REF_BASE",
    "GIT_REF_PARANOIA",
];

/// The output of the git command `command` when it is a `rev-parse --verify` of one name that
/// the request's object batch answers ([`batched_ref`]), built without a new git process.
/// `None` means that git runs.
///
/// The command must read like the batch: the hardened reader's environment, which turns off
/// replace objects, no option that names another repository, and a working folder. Then the
/// batch reads the same refs and objects as the command, so the answer is the same. The batch
/// reads each ref again for each name, so the answer is as live as git's own.
///
/// A name that names an object prints its id, as git does. A peeled name that names nothing
/// gives exit code 1 with `--quiet` or `-q`; without them git runs, so that its error message
/// reaches the caller.
pub(crate) fn verify_answer(command: &Command) -> Option<std::process::Output> {
    if !command.get_args().any(|arg| arg == "--verify") || !crate::memo::free() {
        return None;
    }
    let dir = command.get_current_dir()?;
    let mut hardened = false;
    for (key, value) in command.get_envs() {
        if REPOSITORY_ENV.iter().any(|name| key == OsStr::new(name)) && value.is_some() {
            return None;
        }
        hardened |= key == OsStr::new("GIT_NO_REPLACE_OBJECTS") && value == Some(OsStr::new("1"));
    }
    if !hardened
        || REPOSITORY_ENV
            .iter()
            .any(|name| std::env::var_os(name).is_some())
    {
        return None;
    }
    let mut args = command.get_args().map(OsStr::to_str);
    // Global options before the subcommand: only those that do not change ref reads.
    loop {
        match args.next()?? {
            "rev-parse" => break,
            "-c" => {
                args.next()??;
            }
            "--work-tree" => {
                args.next()??;
            }
            "--literal-pathspecs" | "--no-literal-pathspecs" | "--no-replace-objects" => {}
            _ => return None,
        }
    }
    let (mut verify, mut quiet, mut name) = (false, false, None);
    let rest: Vec<&str> = args.collect::<Option<_>>()?;
    for (index, arg) in rest.iter().enumerate() {
        match *arg {
            "--verify" if name.is_none() => verify = true,
            "-q" | "--quiet" if name.is_none() => quiet = true,
            "--end-of-options" if index + 2 == rest.len() => {}
            arg if name.is_none() && index + 1 == rest.len() => name = Some(arg),
            _ => return None,
        }
    }
    let name = name.filter(|_| verify)?;
    let status = |code: i32| {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        #[cfg(unix)]
        let raw = code << 8;
        #[cfg(windows)]
        let raw = code as u32;
        std::process::ExitStatus::from_raw(raw)
    };
    match batched_ref(dir, name)? {
        Some(oid) => Some(std::process::Output {
            status: status(0),
            stdout: format!("{oid}\n").into_bytes(),
            stderr: Vec::new(),
        }),
        None if quiet => Some(std::process::Output {
            status: status(1),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }),
        None => None,
    }
}

/// Whether `name` ends with `^{commit}` or `^{tree}`.
fn peeled(name: &str) -> bool {
    name.ends_with("^{commit}") || name.ends_with("^{tree}")
}

/// A ref name, with at most a `^{commit}` or `^{tree}` suffix, in the characters of a plain
/// ref. Other revision syntax, such as `@{...}`, `:path` or a leading `-`, goes to
/// `rev-parse`.
fn batchable(name: &str) -> bool {
    let base = name
        .strip_suffix("^{commit}")
        .or_else(|| name.strip_suffix("^{tree}"))
        .unwrap_or(name);
    !base.is_empty()
        && !base.starts_with(['-', '.', '/'])
        && !base.contains("..")
        && base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmed_update_keeps_the_listing_and_sets_the_updated_ref() {
        let repo = crate::git::fixtures::Repo::new();
        let head = repo.head();
        crate::reuse_object_reads(|| {
            let names = vec!["refs/adlc/a".to_string(), "refs/adlc/b".to_string()];
            let list = || -> Result<Vec<Option<String>>, ()> { Ok(vec![Some(head.clone()), None]) };
            assert_eq!(
                reuse_listing(&repo.0, &names, list).unwrap(),
                [Some(head.clone()), None]
            );
            updated(&repo.0, "refs/adlc/b", &head);
            let kept: Vec<Option<String>> =
                reuse_listing(&repo.0, &names, || Err::<Vec<Option<String>>, ()>(())).unwrap();
            assert_eq!(kept, [Some(head.clone()), Some(head.clone())]);
        });
    }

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
            (
                &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
                false,
            ),
            (&["symbolic-ref", "-q", "--short", "HEAD"], false),
            (&["update-index", "--force-remove", "--", "a"], false),
            (&["read-tree", "HEAD"], false),
            (&["add", "-A", "--", "."], false),
            (&["write-tree"], false),
            (&["grep", "-l", "-z", "x"], false),
            (&[], false),
            (&["update-ref", "refs/adlc/cert/x", "a"], true),
            (&["-c", "rev-parse", "commit", "-m", "x"], true),
            (&["commit", "-m", "x"], true),
            (&["fetch", "origin"], true),
            (&["push", "origin"], true),
            (&["checkout", "main"], true),
            (&["symbolic-ref", "HEAD", "refs/heads/x"], true),
            (&["symbolic-ref", "-d", "refs/remotes/origin/HEAD"], true),
            (&["symbolic-ref", "-m", "x", "HEAD", "refs/heads/x"], true),
            (&["symbolic-ref", "--quiet"], true),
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

    /// The open batches of this thread, which answer refs and objects.
    fn open_batches() -> usize {
        crate::memo::batch_count()
    }

    /// The answer of a fresh `git rev-parse --verify --quiet` for `name`.
    fn rev_parse(repo: &Path, name: &str) -> Option<String> {
        let out = crate::git::fixtures::output(
            repo,
            &["rev-parse", "--verify", "--quiet", "--end-of-options", name],
            &[],
        );
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    /// Each row asks the batch for one name in the same request: whether the batch answers,
    /// and, when it does, that the answer is what `rev-parse --verify` prints. A missing name
    /// in the middle leaves the batch open, and the names after it still resolve.
    #[test]
    fn a_batch_with_a_missing_name_answers_the_other_names_like_rev_parse() {
        let repo = crate::git::fixtures::Repo::new();
        let top = repo.0.as_path();
        let head = repo.head();
        crate::git::fixtures::git(top, &["update-ref", "refs/adlc/cert/T-1", &head]);
        // A ref that names a missing object: `rev-parse --verify` prints the id.
        std::fs::write(
            top.join(".git/refs/adlc/gone"),
            format!("{}\n", "1".repeat(head.len())),
        )
        .unwrap();
        // Each row: the name, whether the batch names an object, and whether the batch
        // answers at all. A peeled name that names nothing is an answer: `rev-parse` fails too.
        let rows: &[(&str, bool, bool)] = &[
            ("HEAD", true, true),
            ("refs/adlc/none", false, false),
            ("refs/adlc/cert/T-1", true, true),
            ("refs/adlc/none^{commit}", false, true),
            ("refs/adlc/none^{tree}", false, true),
            ("HEAD^{commit}", true, true),
            ("refs/adlc/gone", false, false),
            ("refs/adlc/gone^{commit}", false, true),
            ("HEAD^{tree}", true, true),
            ("refs/adlc/cert/T-1^{commit}", true, true),
            ("-HEAD", false, false),
            ("HEAD@{0}", false, false),
            ("HEAD~1", false, false),
        ];
        crate::reuse_object_reads(|| {
            for (name, named, answered) in rows {
                let answer = batched_rev(top, name);
                assert_eq!(answer.is_some(), *named, "{name}");
                if answer.is_some() {
                    assert_eq!(answer, rev_parse(top, name), "{name}");
                }
                let answer = batched_ref(top, name);
                assert_eq!(answer.is_some(), *answered, "{name}");
                if let Some(answer) = answer {
                    assert_eq!(answer, rev_parse(top, name), "{name}");
                }
            }
            assert_eq!(open_batches(), 1, "one batch answers the whole read phase");
        });
        assert_eq!(open_batches(), 0, "the batch closes with the request");
        assert_eq!(
            batched_rev(top, "HEAD"),
            None,
            "outside a request, git answers"
        );
        let unborn = crate::git::fixtures::Repo::empty();
        crate::reuse_object_reads(|| {
            assert_eq!(batched_rev(&unborn.0, "HEAD"), None, "an unborn HEAD");
            assert_eq!(crate::git::resolve_live(&unborn.0, "HEAD").unwrap(), None);
        });
    }

    /// Git reads the ref again for each name, so a batched read sees a ref that another
    /// process moved, and one that this thread moved. A ref change by this thread drops the
    /// kept answers and keeps the batch; a check boundary and the request's end close it.
    #[test]
    fn a_batched_read_sees_a_moved_ref_and_the_batch_closes_at_a_check_boundary() {
        let repo = crate::git::fixtures::Repo::new();
        let top = repo.0.as_path();
        let first = repo.head();
        let second = repo.commit("next.txt", "next\n");
        let fixtures = |args: &[&str]| crate::git::fixtures::git(top, args);
        fixtures(&["update-ref", "refs/adlc/moved", &first]);
        crate::reuse_object_reads(|| {
            assert_eq!(batched_rev(top, "refs/adlc/moved"), Some(first.clone()));
            fixtures(&["update-ref", "refs/adlc/moved", &second]);
            assert_eq!(batched_rev(top, "refs/adlc/moved"), Some(second.clone()));
            fixtures(&["pack-refs", "--all"]);
            fixtures(&["update-ref", "refs/adlc/moved", &first]);
            assert_eq!(batched_rev(top, "refs/adlc/moved"), Some(first.clone()));
            fixtures(&["update-ref", "-d", "refs/adlc/moved"]);
            assert_eq!(batched_rev(top, "refs/adlc/moved"), None);
            assert_eq!(open_batches(), 1);
            // A ref change by this thread: the kept answer drops, the batch stays open and
            // reads the moved ref.
            let kept = |answer: &str| {
                let answer = answer.to_string();
                reuse_ref(top, "refs/adlc/own", move || Ok::<_, ()>(Some(answer)))
            };
            assert_eq!(kept("kept"), Ok(Some("kept".into())));
            {
                let _refs = git_runs(&unstarted(&["update-ref", "refs/adlc/own", &second]));
                fixtures(&["update-ref", "refs/adlc/own", &second]);
            }
            assert_eq!(kept("read again"), Ok(Some("read again".into())));
            assert_eq!(
                open_batches(),
                1,
                "a ref change by this thread keeps the batch"
            );
            assert_eq!(batched_rev(top, "refs/adlc/own"), Some(second.clone()));
            assert_eq!(open_batches(), 1, "the same batch reads the moved ref");
            crate::check_boundary(|| assert_eq!(open_batches(), 0, "a check never sees a batch"));
            assert_eq!(open_batches(), 0);
            batched_rev(top, "HEAD").unwrap();
            assert_eq!(open_batches(), 1);
        });
        assert_eq!(open_batches(), 0, "the batch closes with the request");
    }
}
