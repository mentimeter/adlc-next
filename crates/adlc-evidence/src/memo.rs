use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

type Key = (PathBuf, Vec<String>);

/// A change diff: the repository, git's resolved head and base commit ids, and the run.
type DiffKey = (PathBuf, String, String, String);

#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) struct SubjectKey {
    repo: PathBuf,
    head: String,
    base: Option<String>,
    run: Option<String>,
}

#[derive(Default)]
struct Memo {
    depth: usize,
    reads: HashMap<Key, Vec<u8>>,
    /// Outputs of reuse_object_output. Like batch object bytes, they outlive a
    /// check boundary and a program start: they name an object by full id.
    outputs: HashMap<Key, Vec<u8>>,
    /// The full object id width of each repository that `outputs` keys, or none
    /// when git could not name the object format.
    widths: HashMap<PathBuf, Option<usize>>,
    /// Blob bytes of reuse_blob_bytes, for each repository and full blob id. They
    /// outlive a check boundary and a program start, as `outputs` do.
    blobs: HashMap<(PathBuf, Vec<u8>), Vec<u8>>,
    subjects: HashMap<SubjectKey, crate::Digest>,
    commits: HashSet<(PathBuf, String)>,
    diffs: HashMap<DiffKey, Vec<u8>>,
    batches: HashMap<PathBuf, crate::batch::Batch>,
    objects: HashMap<PathBuf, crate::batch::Objects>,
    publishers: HashMap<PathBuf, std::rc::Rc<crate::program::Publisher>>,
    /// Ancestry answers between two commit ids that git resolved in this scope.
    ancestry: HashMap<(PathBuf, String, String), bool>,
    /// Merge bases of two full commit ids in this read phase.
    merge_bases: HashMap<(PathBuf, String, String), String>,
    /// Keys of request steps that [`once_per_request`] finished.
    done: HashSet<String>,
    /// Open [`reuse_writes`] scopes.
    write_depth: usize,
    writers: HashMap<PathBuf, std::rc::Rc<crate::program::Writer>>,
}

thread_local! {
    static MEMO: RefCell<Memo> = RefCell::new(Memo::default());
}

struct Scope;

impl Drop for Scope {
    fn drop(&mut self) {
        MEMO.with_borrow_mut(|memo| {
            memo.depth -= 1;
            if memo.depth == 0 {
                memo.reads.clear();
                memo.outputs.clear();
                memo.widths.clear();
                memo.blobs.clear();
                memo.subjects.clear();
                memo.commits.clear();
                memo.diffs.clear();
                memo.batches.clear();
                memo.objects.clear();
                memo.publishers.clear();
                memo.ancestry.clear();
                memo.merge_bases.clear();
                memo.done.clear();
                if memo.write_depth == 0 {
                    memo.writers.clear();
                }
            }
        });
    }
}

pub fn reuse_object_reads<T>(f: impl FnOnce() -> T) -> T {
    MEMO.with_borrow_mut(|memo| memo.depth += 1);
    let _scope = Scope;
    f()
}

/// End the read phase before running code that can change the repository.
pub fn reset_request_reads() {
    MEMO.with_borrow_mut(|memo| {
        memo.batches.clear();
        memo.reads.clear();
        memo.subjects.clear();
        memo.commits.clear();
        memo.diffs.clear();
        memo.publishers.clear();
        memo.writers.clear();
        memo.ancestry.clear();
        memo.merge_bases.clear();
        memo.done.clear();
        // Successful raw bytes keyed by full object id remain immutable. Keep
        // those request-local bytes, not a process or configuration snapshot.
    });
}

/// Read helpers inside a step may open another batch. Close those helpers too
/// when the step returns, including on unwind; publication then starts fresh.
pub fn check_boundary<T>(f: impl FnOnce() -> T) -> T {
    struct Finished;
    impl Drop for Finished {
        fn drop(&mut self) {
            reset_request_reads();
            crate::batch::trace(serde_json::json!({"event":"adlc_check_finished"}));
        }
    }
    reset_request_reads();
    let _finished = Finished;
    f()
}

pub(crate) fn active() -> bool {
    MEMO.with_borrow(|memo| memo.depth > 0)
}

#[cfg(test)]
pub(crate) fn batch_count() -> usize {
    MEMO.with_borrow(|memo| memo.batches.len())
}

#[cfg(feature = "test-trace")]
#[doc(hidden)]
pub fn request_resource_counts() -> (usize, usize) {
    MEMO.with_borrow(|memo| (memo.batches.len(), memo.publishers.len()))
}

pub(crate) fn publisher(
    repo: &Path,
    build: impl FnOnce() -> Result<crate::program::Publisher, crate::Error>,
) -> Result<std::rc::Rc<crate::program::Publisher>, crate::Error> {
    // This is a read-phase snapshot, not immutable object data. Check boundaries
    // discard it. The engine's first build must happen after the person's check;
    // done_builds_its_first_publisher_after_the_check pins that ordering.
    if !active() {
        return build().map(std::rc::Rc::new);
    }
    MEMO.with_borrow_mut(|memo| {
        if let Some(publisher) = memo.publishers.get(repo) {
            return Ok(publisher.clone());
        }
        let publisher = std::rc::Rc::new(build()?);
        memo.publishers
            .insert(repo.to_path_buf(), publisher.clone());
        Ok(publisher)
    })
}

/// Run `f` as one local write, such as one statement or one evidence entry. Its git
/// writes share one read of the identity and signing settings.
pub(crate) fn reuse_writes<T>(f: impl FnOnce() -> T) -> T {
    struct Writes;
    impl Drop for Writes {
        fn drop(&mut self) {
            MEMO.with_borrow_mut(|memo| {
                memo.write_depth -= 1;
                if memo.write_depth == 0 && memo.depth == 0 {
                    memo.writers.clear();
                }
            });
        }
    }
    MEMO.with_borrow_mut(|memo| memo.write_depth += 1);
    let _writes = Writes;
    f()
}

/// The identity and signing settings for local git writes. Like [`publisher`], they are
/// a snapshot for one request or one [`reuse_writes`] scope, which check boundaries
/// discard. Outside both, each write reads the settings again.
pub(crate) fn writer(
    repo: &Path,
    build: impl FnOnce() -> Result<crate::program::Writer, crate::Error>,
) -> Result<std::rc::Rc<crate::program::Writer>, crate::Error> {
    let shared = MEMO.with_borrow(|memo| memo.depth > 0 || memo.write_depth > 0);
    if !shared {
        return build().map(std::rc::Rc::new);
    }
    if let Some(writer) = MEMO.with_borrow(|memo| memo.writers.get(repo).cloned()) {
        return Ok(writer);
    }
    let writer = std::rc::Rc::new(build()?);
    MEMO.with_borrow_mut(|memo| {
        memo.writers.insert(repo.to_path_buf(), writer.clone());
    });
    Ok(writer)
}

#[cfg(test)]
pub(crate) fn writer_count() -> usize {
    MEMO.with_borrow(|memo| memo.writers.len())
}

#[cfg(test)]
pub(crate) fn object(repo: &Path, oid: &str, kind: &str) -> Option<Result<Vec<u8>, crate::Error>> {
    from_batch(repo, oid, |batch| batch.read(oid, kind))
}

pub(crate) fn maybe_object(
    repo: &Path,
    oid: &str,
    kind: &str,
) -> Option<Result<Option<Vec<u8>>, crate::Error>> {
    from_batch(repo, oid, |batch| batch.read_if_kind(oid, kind))
}

pub(crate) fn message(repo: &Path, oid: &str) -> Option<Result<Option<Vec<u8>>, crate::Error>> {
    from_batch(repo, oid, |batch| batch.message(repo, oid))
}

fn from_batch<T>(
    repo: &Path,
    oid: &str,
    read: impl FnOnce(&mut crate::batch::Batch) -> Result<T, crate::Error>,
) -> Option<Result<T, crate::Error>> {
    // A batch owns a long-lived child with blocking reads; use one-shot reads
    // while a phased start has a deadline instead.
    if !active() || !crate::object_id(oid) || crate::git_deadline().is_some() {
        return None;
    }
    Some(MEMO.with_borrow_mut(|memo| {
        if !memo.batches.contains_key(repo) {
            let objects = memo.objects.entry(repo.to_path_buf()).or_default().clone();
            memo.batches
                .insert(repo.to_path_buf(), crate::batch::Batch::new(repo, objects)?);
        }
        let result = read(memo.batches.get_mut(repo).expect("opened batch"));
        if result.is_err() {
            memo.batches.remove(repo);
        }
        result
    }))
}

pub(crate) fn key(repo: &Path, args: &[&str], input: &[u8]) -> Option<Key> {
    if !input.is_empty() || !MEMO.with_borrow(|memo| memo.depth > 0) {
        return None;
    }
    let oid = match args {
        ["cat-file", "commit", oid]
        | ["ls-tree", "-z", oid]
        | ["show", "-s", "--format=%B", oid] => *oid,
        ["show", path] => path.strip_suffix(":statement.json")?,
        _ => return None,
    };
    if !crate::object_id(oid) {
        return None;
    }
    Some((
        repo.to_path_buf(),
        args.iter().map(|s| s.to_string()).collect(),
    ))
}

pub(crate) fn subject_key(repo: &Path, head: &str, base: Option<&str>) -> Option<SubjectKey> {
    if !MEMO.with_borrow(|memo| memo.depth > 0)
        || !crate::object_id(head)
        || base.is_some_and(|base| !crate::object_id(base))
    {
        return None;
    }
    Some(SubjectKey {
        repo: repo.to_path_buf(),
        head: head.into(),
        base: base.map(str::to_string),
        run: None,
    })
}

pub(crate) fn change_subject_key(
    repo: &Path,
    head: &str,
    change: Option<crate::Change<'_>>,
) -> Option<SubjectKey> {
    let mut key = subject_key(repo, head, change.map(|change| change.base))?;
    // The same full-id pair has a different diff when a different run's data is
    // excluded. The read selector belongs in the key, just like the repository.
    key.run = change.map(|change| change.run.to_string());
    Some(key)
}

pub(crate) fn subject(key: &SubjectKey) -> Option<crate::Digest> {
    MEMO.with_borrow(|memo| memo.subjects.get(key).cloned())
}

pub(crate) fn insert_subject(key: SubjectKey, digest: crate::Digest, resolved_base: Option<&str>) {
    // Forty hex characters can be an abbreviation in a SHA-256 repository.
    // Only git's exact resolved ids can establish a reusable binding.
    if key.head == digest.git_commit && key.base.as_deref() == resolved_base {
        MEMO.with_borrow_mut(|memo| memo.subjects.insert(key, digest));
    }
}

/// Whether git already resolved `reference` to itself as a commit in this scope.
/// Only git's own output is kept, so a 40-character abbreviation of a SHA-256
/// id never matches, and a ref name never qualifies.
pub(crate) fn known_commit(repo: &Path, reference: &str) -> bool {
    crate::object_id(reference)
        && MEMO.with_borrow(|memo| {
            memo.depth > 0
                && memo
                    .commits
                    .contains(&(repo.to_path_buf(), reference.to_string()))
        })
}

/// Keep a commit id that git printed for a successful `^{commit}` resolution.
pub(crate) fn insert_commit(repo: &Path, commit: &str) {
    MEMO.with_borrow_mut(|memo| {
        if memo.depth > 0 && crate::object_id(commit) {
            memo.commits
                .insert((repo.to_path_buf(), commit.to_string()));
        }
    });
}

/// The commit id of `reference` in `repo`. Inside a request, a full id that git already
/// printed for a `^{commit}` resolution in this repository is returned without git.
/// `resolve` runs git; its output is kept for later calls.
pub fn reuse_commit<E>(
    repo: &Path,
    reference: &str,
    resolve: impl FnOnce() -> Result<String, E>,
) -> Result<String, E> {
    if known_commit(repo, reference) {
        return Ok(reference.to_string());
    }
    let commit = resolve()?;
    insert_commit(repo, &commit);
    Ok(commit)
}

/// Whether `ancestor` is an ancestor of `descendant` in `repo`. Inside a request, the
/// answer for two full ids that git already resolved as commits in this repository is
/// kept: the ancestry of two commit objects cannot change. `check` runs git. A failure
/// is never kept.
pub fn reuse_ancestry<E>(
    repo: &Path,
    ancestor: &str,
    descendant: &str,
    check: impl FnOnce() -> Result<bool, E>,
) -> Result<bool, E> {
    let key = (known_commit(repo, ancestor) && known_commit(repo, descendant)).then(|| {
        (
            repo.to_path_buf(),
            ancestor.to_string(),
            descendant.to_string(),
        )
    });
    if let Some(answer) = key
        .as_ref()
        .and_then(|key| MEMO.with_borrow(|memo| memo.ancestry.get(key).copied()))
    {
        return Ok(answer);
    }
    let answer = check()?;
    if let Some(key) = key {
        MEMO.with_borrow_mut(|memo| memo.ancestry.insert(key, answer));
    }
    Ok(answer)
}

/// The merge base of `base` and `head` in `repo`, as `git merge-base <base> <head>` prints
/// it. Inside a request, the answer for two full ids is kept until the next check
/// boundary, like [`reuse_ancestry`]: the history of two commit objects cannot change
/// within one read phase. An id qualifies when git already printed it as a commit in this
/// repository, or when it has the repository's full object id width, so an abbreviation is
/// never a key. `read` runs git. A failure is never kept.
pub fn reuse_merge_base<E>(
    repo: &Path,
    base: &str,
    head: &str,
    read: impl FnOnce() -> Result<String, E>,
) -> Result<String, E> {
    let full = |oid: &str| {
        known_commit(repo, oid) || (crate::object_id(oid) && full_width(repo) == Some(oid.len()))
    };
    let key = (active() && full(base) && full(head))
        .then(|| (repo.to_path_buf(), base.to_string(), head.to_string()));
    if let Some(merge) = key
        .as_ref()
        .and_then(|key| MEMO.with_borrow(|memo| memo.merge_bases.get(key).cloned()))
    {
        return Ok(merge);
    }
    let merge = read()?;
    if let Some(key) = key {
        MEMO.with_borrow_mut(|memo| memo.merge_bases.insert(key, merge.clone()));
    }
    Ok(merge)
}

/// Runs `step` once per request for `key`, for a step whose success holds for the rest of
/// the request, such as copying a ref into a request's own view. Outside a request, or
/// after a failure, `step` runs on every call.
pub fn once_per_request<E>(key: &str, step: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
    if MEMO.with_borrow(|memo| memo.depth > 0 && memo.done.contains(key)) {
        return Ok(());
    }
    step()?;
    MEMO.with_borrow_mut(|memo| {
        if memo.depth > 0 {
            memo.done.insert(key.to_string());
        }
    });
    Ok(())
}

/// The key of a change diff between two commit ids that git resolved.
pub(crate) fn diff_key(repo: &Path, head: &str, change: crate::Change<'_>) -> Option<DiffKey> {
    (active() && known_commit(repo, head) && known_commit(repo, change.base)).then(|| {
        (
            repo.to_path_buf(),
            head.to_string(),
            change.base.to_string(),
            change.run.to_string(),
        )
    })
}

pub(crate) fn diff(key: &DiffKey) -> Option<Vec<u8>> {
    MEMO.with_borrow(|memo| memo.diffs.get(key).cloned())
}

pub(crate) fn insert_diff(key: DiffKey, bytes: Vec<u8>) {
    MEMO.with_borrow_mut(|memo| memo.diffs.insert(key, bytes));
}

/// The raw diff of two committed trees, as `adlc_signals::diff_between` reads it.
const TREE_DIFF: [&str; 8] = [
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--ignore-submodules=none",
    "--raw",
    "--no-abbrev",
    "-z",
];

/// The key of a read whose output depends only on objects that it names by full id.
fn output_key(repo: &Path, args: &[&str]) -> Option<Key> {
    if !active() {
        return None;
    }
    let peeled = |spec: &str| {
        spec.strip_suffix("^{tree}")
            .or_else(|| spec.strip_suffix("^{commit}"))
            .map(str::to_owned)
    };
    let oids: Vec<String> = match args {
        ["cat-file", "commit" | "blob", oid]
        | ["ls-tree", "-z", oid]
        | ["ls-tree", "-r", "-z", oid]
        | ["--literal-pathspecs", "ls-tree", "-l", "-z", oid, "--", _] => vec![(*oid).into()],
        ["rev-parse", "--verify", spec] | ["rev-parse", "--verify", "--end-of-options", spec] => {
            vec![peeled(spec)?]
        }
        [diff @ .., from, to, "--"] if *diff == TREE_DIFF => vec![(*from).into(), (*to).into()],
        _ => return None,
    };
    // A 40-character id is an abbreviation in a SHA-256 repository, so only
    // the repository's own full width qualifies.
    let width = full_width(repo)?;
    if !oids
        .iter()
        .all(|oid| oid.len() == width && crate::object_id(oid))
    {
        return None;
    }
    Some((
        repo.to_path_buf(),
        args.iter().map(|s| s.to_string()).collect(),
    ))
}

/// The length of a full object id in `repo`: 40 for SHA-1 and 64 for SHA-256.
/// Git names the object format once per request. Without an answer, no read of
/// `repo` is kept.
fn full_width(repo: &Path) -> Option<usize> {
    if let Some(width) = MEMO.with_borrow(|memo| memo.widths.get(repo).copied()) {
        return width;
    }
    let width = crate::git_read_command(repo).ok().and_then(|mut command| {
        let out = crate::git_output(command.args(["rev-parse", "--show-object-format"]), &[])
            .ok()
            .filter(|out| out.status.success())?;
        match out.stdout.as_slice() {
            b"sha1\n" => Some(40),
            b"sha256\n" => Some(64),
            _ => None,
        }
    });
    MEMO.with_borrow_mut(|memo| memo.widths.insert(repo.to_path_buf(), width));
    width
}

/// Runs a git read once per request scope when its output depends only on
/// objects that it names by full id: a blob, commit or tree listing, a tree or
/// commit id peeled from a full id, and the raw diff of two full ids. Other
/// reads, and reads outside a scope, always run. Git reads these without
/// replace objects, so, like the batch's object bytes, the output stays for the
/// whole request, across check boundaries and program starts. A failed read is
/// not kept. `repo` is the folder that the read runs in, with the repository's
/// own object store.
pub fn reuse_object_output<E>(
    repo: &Path,
    args: &[&str],
    read: impl FnOnce() -> Result<Vec<u8>, E>,
) -> Result<Vec<u8>, E> {
    let key = output_key(repo, args);
    if let Some(bytes) = key
        .as_ref()
        .and_then(|key| MEMO.with_borrow(|memo| memo.outputs.get(key).cloned()))
    {
        return Ok(bytes);
    }
    let bytes = read()?;
    if let Some(key) = key {
        MEMO.with_borrow_mut(|memo| memo.outputs.insert(key, bytes.clone()));
    }
    Ok(bytes)
}

/// The bytes of each blob in `ids`, in order, read once per request scope. A blob is
/// kept only when its id has the full width of `repo`'s object format, so an
/// abbreviation is never a key. Its bytes cannot change: git reads them without replace
/// objects. Like [`reuse_object_output`], they stay across check boundaries and program
/// starts. `read` runs git for the ids that are not kept yet, each id once, and returns
/// their bytes in the order that it got them. Outside a scope, `read` gets every id. A
/// failure is never kept. `repo` is the folder that the read runs in, with the
/// repository's own object store.
pub fn reuse_blob_bytes<E>(
    repo: &Path,
    ids: &[&[u8]],
    read: impl FnOnce(&[&[u8]]) -> Result<Vec<Vec<u8>>, E>,
) -> Result<Vec<Vec<u8>>, E> {
    if !active() {
        return read(ids);
    }
    let key = |id: &[u8]| (repo.to_path_buf(), id.to_vec());
    let kept = |id: &[u8]| MEMO.with_borrow(|memo| memo.blobs.get(&key(id)).cloned());
    let mut missing: Vec<&[u8]> = Vec::new();
    for id in ids {
        if kept(id).is_none() && !missing.contains(id) {
            missing.push(id);
        }
    }
    let mut fresh: HashMap<&[u8], Vec<u8>> = HashMap::new();
    if !missing.is_empty() {
        let bytes = read(&missing)?;
        assert_eq!(bytes.len(), missing.len(), "one result for each blob id");
        if let Some(width) = full_width(repo) {
            let full = |id: &[u8]| {
                id.len() == width && std::str::from_utf8(id).is_ok_and(crate::object_id)
            };
            MEMO.with_borrow_mut(|memo| {
                for (id, bytes) in missing.iter().zip(&bytes) {
                    if full(id) {
                        memo.blobs.insert(key(id), bytes.clone());
                    }
                }
            });
        }
        fresh.extend(missing.into_iter().zip(bytes));
    }
    Ok(ids
        .iter()
        .map(|id| {
            fresh
                .get(id)
                .cloned()
                .or_else(|| kept(id))
                .expect("a kept or fresh blob")
        })
        .collect())
}

pub(crate) fn get(key: &Key) -> Option<Vec<u8>> {
    MEMO.with_borrow(|memo| memo.reads.get(key).cloned())
}

pub(crate) fn insert(key: Key, bytes: Vec<u8>) {
    MEMO.with_borrow_mut(|memo| memo.reads.insert(key, bytes));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts the git runs that a closure stands for.
    fn counted<T: Clone>(
        runs: &std::cell::Cell<usize>,
        answer: T,
    ) -> impl FnOnce() -> Result<T, ()> {
        move || {
            runs.set(runs.get() + 1);
            Ok(answer)
        }
    }

    #[test]
    fn a_request_keeps_only_commit_ids_and_ancestry_that_git_printed() {
        let repo = Path::new("synthetic");
        let other = Path::new("other");
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let runs = std::cell::Cell::new(0);
        // Outside a request, every call runs git.
        for _ in 0..2 {
            reuse_commit(repo, &a, counted(&runs, a.clone())).unwrap();
            reuse_ancestry(repo, &a, &b, counted(&runs, true)).unwrap();
        }
        assert_eq!(runs.get(), 4);
        reuse_object_reads(|| {
            runs.set(0);
            // A ref name is resolved every time, and never answers for its commit.
            reuse_commit(repo, "refs/heads/main", counted(&runs, a.clone())).unwrap();
            reuse_commit(repo, "refs/heads/main", counted(&runs, a.clone())).unwrap();
            assert_eq!(runs.get(), 2);
            // Git printed `a`, so `a` is not resolved again in this repository only.
            assert_eq!(
                reuse_commit(repo, &a, counted(&runs, b.clone())).unwrap(),
                a
            );
            assert_eq!(runs.get(), 2);
            reuse_commit(other, &a, counted(&runs, a.clone())).unwrap();
            assert_eq!(runs.get(), 3);
            // Ancestry is kept only when git printed both ids.
            assert!(reuse_ancestry(repo, &a, &b, counted(&runs, true)).unwrap());
            assert!(reuse_ancestry(repo, &a, &b, counted(&runs, true)).unwrap());
            assert_eq!(runs.get(), 5);
            reuse_commit(repo, &b, counted(&runs, b.clone())).unwrap();
            assert_eq!(runs.get(), 6);
            assert!(!reuse_ancestry(repo, &a, &b, counted(&runs, false)).unwrap());
            assert!(!reuse_ancestry(repo, &a, &b, counted(&runs, true)).unwrap());
            assert_eq!(runs.get(), 7, "one ancestry answer for a known pair");
            // The reverse pair is another question.
            assert!(reuse_ancestry(repo, &b, &a, counted(&runs, true)).unwrap());
            assert_eq!(runs.get(), 8);
            // A failure is never kept.
            let failed: Result<bool, ()> = reuse_ancestry(repo, &b, &b, || Err(()));
            assert!(failed.is_err());
            assert!(reuse_ancestry(repo, &b, &b, counted(&runs, true)).unwrap());
            assert_eq!(runs.get(), 9);
            // A check boundary drops the kept answers.
            reset_request_reads();
            reuse_commit(repo, &a, counted(&runs, a.clone())).unwrap();
            assert_eq!(runs.get(), 10);
        });
        // The next request starts empty.
        reuse_object_reads(|| {
            runs.set(0);
            reuse_commit(repo, &a, counted(&runs, a.clone())).unwrap();
            assert_eq!(runs.get(), 1);
        });
    }

    #[test]
    fn a_request_keeps_merge_bases_of_full_ids_until_a_check_boundary() {
        let owner = crate::git::fixtures::Repo::empty();
        for (format, width) in [("sha1", 40), ("sha256", 64)] {
            let repo = repository(&owner.0, format);
            let repo = repo.as_path();
            let (a, b, m) = ("a".repeat(width), "b".repeat(width), "c".repeat(width));
            let runs = std::cell::Cell::new(0);
            let merge_base = |base: &str, head: &str, answer: &str| {
                reuse_merge_base(repo, base, head, counted(&runs, answer.to_string())).unwrap()
            };
            merge_base(&a, &b, &m);
            merge_base(&a, &b, &m);
            assert_eq!(runs.get(), 2, "{format}: outside a request every call runs");
            reuse_object_reads(|| {
                runs.set(0);
                // Full ids of the repository's width qualify without a resolve.
                assert_eq!(merge_base(&a, &b, &m), m);
                assert_eq!(merge_base(&a, &b, &a), m, "{format}: the kept answer");
                assert_eq!(runs.get(), 1);
                // The reverse pair and another repository are other questions.
                merge_base(&b, &a, &m);
                reuse_merge_base(&owner.0, &a, &b, counted(&runs, m.clone())).unwrap();
                assert_eq!(runs.get(), 3);
                // A ref name or an abbreviation runs git every time. Forty characters
                // are an abbreviation in a SHA-256 repository.
                for name in ["main", &a[..width - 1], &a[..40]] {
                    let before = runs.get();
                    merge_base(name, &b, &m);
                    merge_base(name, &b, &m);
                    let expected = if name.len() == width { 0 } else { 2 };
                    assert_eq!(runs.get() - before, expected, "{format}: {name}");
                }
                // A failure is never kept.
                runs.set(0);
                let failed: Result<String, ()> = reuse_merge_base(repo, &b, &b, || Err(()));
                assert!(failed.is_err());
                merge_base(&b, &b, &b);
                merge_base(&b, &b, &b);
                assert_eq!(runs.get(), 1);
                // A check boundary drops the kept answers.
                reset_request_reads();
                merge_base(&a, &b, &m);
                assert_eq!(runs.get(), 2);
            });
            // A new request starts empty.
            reuse_object_reads(|| {
                runs.set(0);
                merge_base(&a, &b, &m);
                assert_eq!(runs.get(), 1);
            });
        }
    }

    #[test]
    fn merge_bases_without_an_object_format_need_printed_commit_ids() {
        let repo = Path::new("synthetic-folder-that-is-not-a-repository");
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let runs = std::cell::Cell::new(0);
        reuse_object_reads(|| {
            reuse_merge_base(repo, &a, &b, counted(&runs, a.clone())).unwrap();
            reuse_merge_base(repo, &a, &b, counted(&runs, a.clone())).unwrap();
            assert_eq!(runs.get(), 2, "no object format: no kept answer");
            // Ids that git printed as commits qualify without the object format.
            reuse_commit(repo, &a, counted(&runs, a.clone())).unwrap();
            reuse_commit(repo, &b, counted(&runs, b.clone())).unwrap();
            reuse_merge_base(repo, &a, &b, counted(&runs, a.clone())).unwrap();
            reuse_merge_base(repo, &a, &b, counted(&runs, a.clone())).unwrap();
            assert_eq!(runs.get(), 5);
        });
    }

    #[test]
    fn a_request_step_runs_once_after_its_first_success() {
        let runs = std::cell::Cell::new(0);
        let step = |result: Result<(), ()>| {
            let runs = &runs;
            move || {
                runs.set(runs.get() + 1);
                result
            }
        };
        once_per_request("copy", step(Ok(()))).unwrap();
        once_per_request("copy", step(Ok(()))).unwrap();
        assert_eq!(runs.get(), 2, "outside a request every call runs");
        reuse_object_reads(|| {
            runs.set(0);
            assert!(once_per_request("copy", step(Err(()))).is_err());
            once_per_request("copy", step(Ok(()))).unwrap();
            once_per_request("copy", step(Ok(()))).unwrap();
            assert_eq!(runs.get(), 2, "a failure runs again; a success runs once");
            once_per_request("another", step(Ok(()))).unwrap();
            assert_eq!(runs.get(), 3);
            reset_request_reads();
            once_per_request("copy", step(Ok(()))).unwrap();
            assert_eq!(runs.get(), 4, "a check boundary runs the step again");
        });
        reuse_object_reads(|| {
            once_per_request("copy", step(Ok(()))).unwrap();
        });
        assert_eq!(runs.get(), 5, "each request runs the step again");
    }

    #[test]
    fn subject_keys_require_full_ids_and_keep_repository_head_and_base_separate() {
        let repo = Path::new("synthetic");
        let head = "a".repeat(40);
        let base = "b".repeat(40);
        assert!(subject_key(repo, &head, Some(&base)).is_none());
        reuse_object_reads(|| {
            for width in [40, 64] {
                assert!(subject_key(repo, &"a".repeat(width), Some(&"b".repeat(width))).is_some());
                assert!(subject_key(repo, &"a".repeat(width), None).is_some());
            }
            for invalid in [
                "HEAD".into(),
                "refs/heads/main".into(),
                "a".repeat(39),
                "a".repeat(41),
                "A".repeat(40),
                "g".repeat(40),
            ] {
                assert!(subject_key(repo, &invalid, Some(&base)).is_none());
                assert!(subject_key(repo, &head, Some(&invalid)).is_none());
            }
            let key = subject_key(repo, &head, Some(&base)).unwrap();
            let digest = crate::Digest {
                git_commit: head.clone(),
                git_tree: "c".repeat(40),
                patch_id: Some("d".repeat(40)),
            };
            insert_subject(key.clone(), digest.clone(), Some(&base));
            assert_eq!(subject(&key), Some(digest));
            for other in [
                subject_key(Path::new("other"), &head, Some(&base)),
                subject_key(repo, &base, Some(&head)),
                subject_key(repo, &head, Some(&head)),
                subject_key(repo, &head, None),
            ] {
                assert!(subject(&other.unwrap()).is_none());
            }
        });
        reuse_object_reads(|| {
            assert!(subject(&subject_key(repo, &head, Some(&base)).unwrap()).is_none());
        });
    }

    #[test]
    fn subject_scopes_are_thread_local_and_clear_on_unwind() {
        let repo = Path::new("synthetic");
        let head = "a".repeat(40);
        let key = || subject_key(repo, &head, None).unwrap();
        let result = std::panic::catch_unwind(|| {
            reuse_object_reads(|| {
                insert_subject(
                    key(),
                    crate::Digest {
                        git_commit: head.clone(),
                        git_tree: "b".repeat(40),
                        patch_id: None,
                    },
                    None,
                );
                std::thread::scope(|scope| {
                    scope.spawn(|| reuse_object_reads(|| assert!(subject(&key()).is_none())));
                });
                assert!(subject(&key()).is_some());
                reuse_object_reads(|| panic!("synthetic subject unwind"));
            });
        });
        assert!(result.is_err());
        reuse_object_reads(|| assert!(subject(&key()).is_none()));
    }

    #[test]
    fn only_exact_full_id_reads_with_empty_input_qualify() {
        let repo = Path::new("synthetic");
        let oid = "a".repeat(40);
        assert!(key(repo, &["cat-file", "commit", &oid], &[]).is_none());
        reuse_object_reads(|| {
            for width in [40, 64] {
                let oid = "a".repeat(width);
                let path = format!("{oid}:statement.json");
                for args in [
                    vec!["cat-file", "commit", &oid],
                    vec!["ls-tree", "-z", &oid],
                    vec!["show", "-s", "--format=%B", &oid],
                    vec!["show", &path],
                ] {
                    assert!(key(repo, &args, &[]).is_some());
                    assert!(key(repo, &args, b"input").is_none());
                    let mut extra = args;
                    extra.push("--");
                    assert!(key(repo, &extra, &[]).is_none());
                }
            }
            for oid in [
                "HEAD".into(),
                "a".repeat(39),
                "a".repeat(41),
                "A".repeat(40),
                "g".repeat(40),
            ] {
                assert!(key(repo, &["cat-file", "commit", &oid], &[]).is_none());
            }
            assert!(key(repo, &["show", &format!("{oid}:other.json")], &[]).is_none());
            assert!(key(repo, &["cat-file", "blob", &oid], &[]).is_none());
            assert!(key(repo, &["rev-parse", &oid], &[]).is_none());
            let first = key(repo, &["cat-file", "commit", &oid], &[]).unwrap();
            insert(first.clone(), b"synthetic bytes".to_vec());
            assert_eq!(get(&first).unwrap(), b"synthetic bytes");
            let other = key(Path::new("other"), &["cat-file", "commit", &oid], &[]).unwrap();
            assert!(get(&other).is_none());
        });
    }

    /// Reads `args` through the memo and returns whether git would have run.
    fn ran(repo: &Path, args: &[&str]) -> bool {
        let mut ran = false;
        reuse_object_output(repo, args, || {
            ran = true;
            Ok::<_, ()>(b"synthetic output".to_vec())
        })
        .unwrap();
        ran
    }

    /// A new repository with `format` objects, in its own folder of `owner`.
    fn repository(owner: &Path, format: &str) -> PathBuf {
        let path = owner.join(format);
        crate::git::fixtures::git(
            owner,
            &[
                "init",
                "--quiet",
                &format!("--object-format={format}"),
                path.to_str().unwrap(),
            ],
        );
        path
    }

    #[test]
    fn object_outputs_need_full_ids_and_outlive_resets_but_not_the_request() {
        let owner = crate::git::fixtures::Repo::empty();
        for (format, width) in [("sha1", 40), ("sha256", 64)] {
            let repo = repository(&owner.0, format);
            let repo = repo.as_path();
            let oid = "c".repeat(width);
            let other = "d".repeat(width);
            let tree = format!("{oid}^{{tree}}");
            let commit = format!("{oid}^{{commit}}");
            let diff = |from: &str, to: &str| -> Vec<String> {
                TREE_DIFF
                    .iter()
                    .map(|arg| (*arg).to_string())
                    .chain([from.to_string(), to.to_string(), "--".to_string()])
                    .collect()
            };
            let listing = ["ls-tree", "-r", "-z", oid.as_str()];
            assert!(
                ran(repo, &listing) && ran(repo, &listing),
                "no request: always read"
            );
            reuse_object_reads(|| {
                let path = ".adlc/config.json";
                let full_diff = diff(&oid, &other);
                for args in [
                    vec!["cat-file", "blob", &oid],
                    vec!["cat-file", "commit", &oid],
                    vec!["ls-tree", "-z", &oid],
                    vec!["ls-tree", "-r", "-z", &oid],
                    vec![
                        "--literal-pathspecs",
                        "ls-tree",
                        "-l",
                        "-z",
                        &oid,
                        "--",
                        path,
                    ],
                    vec!["rev-parse", "--verify", &tree],
                    vec!["rev-parse", "--verify", "--end-of-options", &tree],
                    vec!["rev-parse", "--verify", "--end-of-options", &commit],
                    full_diff.iter().map(String::as_str).collect(),
                ] {
                    assert!(ran(repo, &args), "{format} {args:?} first read");
                    assert!(!ran(repo, &args), "{format} {args:?} must be kept");
                    reset_request_reads();
                    check_boundary(|| {
                        assert!(!ran(repo, &args), "{format} {args:?} must outlive resets")
                    });
                    assert!(ran(&owner.0, &args), "{format} {args:?} other repository");
                }
                // The other format's width is an abbreviation or not an id here.
                let short = "e".repeat(104 - width);
                let short_tree = format!("{short}^{{tree}}");
                let head_diff = diff(&oid, "HEAD");
                let short_diff = diff(&oid, &short);
                let extra_diff = [diff(&oid, &other), vec!["path".into()]].concat();
                for args in [
                    vec!["cat-file", "blob", short.as_str()],
                    vec!["ls-tree", "-r", "-z", &short],
                    vec!["rev-parse", "--verify", &short_tree],
                    short_diff.iter().map(String::as_str).collect(),
                    vec!["cat-file", "blob", "HEAD"],
                    vec!["cat-file", "blob", &format!("{oid}:path")],
                    vec!["ls-tree", "-z", "HEAD"],
                    vec!["ls-tree", "-r", "-z", "refs/heads/main"],
                    vec!["ls-tree", "-r", "-z", &"a".repeat(width - 1)],
                    vec!["ls-tree", "-r", "-z", &"A".repeat(width)],
                    vec!["ls-tree", "-r", "-z", "--name-only", &oid],
                    vec![
                        "--literal-pathspecs",
                        "ls-tree",
                        "-l",
                        "-z",
                        "HEAD",
                        "--",
                        "path",
                    ],
                    vec!["rev-parse", "--verify", "HEAD^{tree}"],
                    vec!["rev-parse", "--verify", "--end-of-options", "HEAD^{commit}"],
                    vec!["rev-parse", "--verify", &oid],
                    vec!["rev-parse", &tree],
                    vec!["rev-parse", "--verify", &format!("{oid}^{{blob}}")],
                    head_diff.iter().map(String::as_str).collect(),
                    extra_diff.iter().map(String::as_str).collect(),
                    vec!["ls-files", "--stage", "-z"],
                ] {
                    assert!(ran(repo, &args), "{format} {args:?} first read");
                    assert!(ran(repo, &args), "{format} {args:?} must read again");
                }
                // A failed read is not kept.
                let failed = ["cat-file", "blob", other.as_str()];
                assert!(
                    reuse_object_output(repo, &failed, || Err::<Vec<u8>, _>("synthetic")).is_err()
                );
                assert!(ran(repo, &failed) && !ran(repo, &failed));
                std::thread::scope(|scope| {
                    scope.spawn(|| reuse_object_reads(|| assert!(ran(repo, &failed))));
                });
            });
            reuse_object_reads(|| assert!(ran(repo, &listing), "a new request reads again"));
        }
    }

    /// Reads the bytes of `ids` through the memo and returns the ids that git read.
    fn blobs_read(repo: &Path, ids: &[&str]) -> Vec<String> {
        let ids: Vec<&[u8]> = ids.iter().map(|id| id.as_bytes()).collect();
        let mut asked = Vec::new();
        let bytes = reuse_blob_bytes(repo, &ids, |missing| {
            asked.extend(
                missing
                    .iter()
                    .map(|id| String::from_utf8(id.to_vec()).unwrap()),
            );
            Ok::<_, ()>(
                missing
                    .iter()
                    .map(|id| [b"bytes of ", *id].concat())
                    .collect(),
            )
        })
        .unwrap();
        for (id, bytes) in ids.iter().zip(bytes) {
            assert_eq!(
                bytes,
                [b"bytes of ", *id].concat(),
                "bytes in the asked order"
            );
        }
        asked
    }

    #[test]
    fn blob_bytes_need_full_ids_and_outlive_resets_but_not_the_request() {
        let owner = crate::git::fixtures::Repo::empty();
        for (format, width) in [("sha1", 40), ("sha256", 64)] {
            let repo = repository(&owner.0, format);
            let repo = repo.as_path();
            let (a, b) = ("a".repeat(width), "b".repeat(width));
            assert_eq!(
                blobs_read(repo, &[&a, &a]),
                [a.as_str(), a.as_str()],
                "no request: always read"
            );
            reuse_object_reads(|| {
                assert_eq!(
                    blobs_read(repo, &[&a, &b, &a]),
                    [a.as_str(), b.as_str()],
                    "each id once"
                );
                assert!(blobs_read(repo, &[&b, &a]).is_empty(), "{format} kept");
                reset_request_reads();
                check_boundary(|| {
                    assert!(
                        blobs_read(repo, &[&a]).is_empty(),
                        "{format} outlives resets"
                    )
                });
                assert_eq!(
                    blobs_read(&owner.0, &[&a]),
                    [a.as_str()],
                    "another repository"
                );
                // The other format's width is an abbreviation or not an id here.
                let short = "e".repeat(104 - width);
                for id in [short.as_str(), "HEAD", &"A".repeat(width), &a[1..]] {
                    assert_eq!(blobs_read(repo, &[id]), [id]);
                    assert_eq!(blobs_read(repo, &[id]), [id], "{format} {id} read again");
                }
                // A failed read is not kept.
                let c = "c".repeat(width);
                let ids = [c.as_bytes()];
                assert!(reuse_blob_bytes(repo, &ids, |_| Err::<Vec<Vec<u8>>, _>(())).is_err());
                assert_eq!(blobs_read(repo, &[&c]), [c.as_str()]);
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        reuse_object_reads(|| assert_eq!(blobs_read(repo, &[&c]), [c.as_str()]))
                    });
                });
            });
            reuse_object_reads(|| {
                assert_eq!(
                    blobs_read(repo, &[&a]),
                    [a.as_str()],
                    "a new request reads again"
                )
            });
        }
        // A folder without an object format keeps nothing.
        let missing = owner.0.join("missing");
        let a = "a".repeat(40);
        reuse_object_reads(|| {
            assert_eq!(blobs_read(&missing, &[&a]), [a.as_str()]);
            assert_eq!(blobs_read(&missing, &[&a]), [a.as_str()]);
        });
    }

    #[test]
    fn a_folder_without_an_object_format_keeps_no_output() {
        let owner = crate::git::fixtures::Repo::empty();
        let missing = owner.0.join("missing");
        let args = ["ls-tree", "-r", "-z", &"a".repeat(40)];
        reuse_object_reads(|| {
            assert!(ran(&missing, &args) && ran(&missing, &args));
        });
    }
}
