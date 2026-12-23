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
    /// The full object id width of each repository in this request, or none when git
    /// could not name the object format. A repository keeps its object format, so the
    /// width lasts for the whole request.
    widths: HashMap<PathBuf, Option<usize>>,
    /// What [`reuse_layout`] and [`reuse_layout_read`] kept: the folders of each checkout
    /// top, for each kind of read, for the whole request.
    layouts: HashMap<(PathBuf, &'static str), String>,
    /// Blob bytes of reuse_blob_bytes, for each repository and full blob id. They
    /// outlive a check boundary and a program start, as `outputs` do.
    blobs: HashMap<(PathBuf, Vec<u8>), Vec<u8>>,
    subjects: HashMap<SubjectKey, crate::Digest>,
    commits: HashSet<(PathBuf, String)>,
    diffs: HashMap<DiffKey, Vec<u8>>,
    batches: HashMap<PathBuf, crate::batch::Batch>,
    /// The open writers of [`write_batch`], for each repository and kind of write.
    writes: HashMap<(PathBuf, crate::write_batch::Kind), crate::write_batch::WriteBatch>,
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
    /// Filter and hook scans for each repository and scan form, with the stamp of the config
    /// files when the scan began. A scan with a stamp lasts while the stamp holds; one without
    /// lasts for its read phase.
    readers: HashMap<(PathBuf, bool), Kept<ReaderScan>>,
    /// `git remote` lists for each repository, kept as `readers` are.
    remotes: HashMap<PathBuf, Kept<Vec<String>>>,
    /// Whether git prints commit messages as UTF-8, for each repository in this read phase.
    encodings: HashMap<PathBuf, bool>,
}

type ReaderScan = (crate::program::GitReader, crate::program::CheckoutSettings);

/// A config answer, the stamp of the config files when it was read, and whether it crossed a
/// check boundary since. Inside its read phase the answer holds as it is. After a boundary it
/// holds only while the stamp is the same.
struct Kept<T> {
    value: T,
    stamp: Option<ConfigStamp>,
    crossed: bool,
}

impl<T: Clone> Kept<T> {
    fn new(value: T, stamp: Option<ConfigStamp>) -> Self {
        Kept {
            value,
            stamp,
            crossed: false,
        }
    }

    /// Whether the answer can outlive a check boundary: it has a stamp.
    fn cross(&mut self) -> bool {
        self.crossed = true;
        self.stamp.is_some()
    }

    /// The answer, when it still holds for `repo`.
    fn take(&mut self, repo: &Path) -> Option<T> {
        if self.crossed {
            if config_stamp(repo) != self.stamp {
                return None;
            }
            self.crossed = false;
        }
        Some(self.value.clone())
    }
}

/// The state of each config file that git reads for a repository: its path, and its size,
/// change time and file id, or none when it is missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfigStamp(Vec<(PathBuf, Option<FileNote>)>);

/// The size, the change time in nanoseconds and the file id of one config file.
type FileNote = (u64, i128, u64);

/// The change time in nanoseconds and the file id of a file.
#[cfg(unix)]
fn file_id(meta: &std::fs::Metadata) -> Option<(i128, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((
        i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()),
        meta.ino(),
    ))
}

#[cfg(not(unix))]
fn file_id(_: &std::fs::Metadata) -> Option<(i128, u64)> {
    None
}

/// The stamp of the config files of the repository at `repo`, a checkout top or a git folder
/// (contract §9.2, "Config reads within a request"). `None` when the core cannot name each
/// file, or when a file includes another file: then a config answer lasts one read phase.
pub(crate) fn config_stamp(repo: &Path) -> Option<ConfigStamp> {
    if cfg!(windows) || std::env::var_os("GIT_CONFIG").is_some() {
        return None;
    }
    let dot = repo.join(".git");
    let git_dir = match std::fs::symlink_metadata(&dot) {
        Ok(meta) if meta.is_dir() => dot,
        Ok(meta) if meta.is_file() => {
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text.trim_end().strip_prefix("gitdir: ")?;
            repo.join(target)
        }
        Ok(_) => return None,
        Err(_) if repo.join("HEAD").is_file() && repo.join("config").is_file() => {
            repo.to_path_buf()
        }
        Err(_) => return None,
    };
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => git_dir.join(text.trim_end()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(_) => return None,
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    let mut files = vec![common.join("config"), git_dir.join("config.worktree")];
    match std::env::var_os("GIT_CONFIG_GLOBAL") {
        Some(global) => files.push(PathBuf::from(global)),
        None => {
            files.extend(home.map(|home| home.join(".gitconfig")));
            files.extend(xdg.map(|xdg| xdg.join("git/config")));
        }
    }
    if std::env::var_os("GIT_CONFIG_NOSYSTEM").is_none() {
        files.push(
            std::env::var_os("GIT_CONFIG_SYSTEM")
                .map_or_else(|| PathBuf::from("/etc/gitconfig"), PathBuf::from),
        );
    }
    let mut stamp = Vec::with_capacity(files.len());
    for file in files {
        let state = match std::fs::metadata(&file) {
            Ok(meta) => {
                // An included file can change on its own, so it ends the kept answer.
                let text = std::fs::read(&file).ok()?;
                if text
                    .to_ascii_lowercase()
                    .windows(8)
                    .any(|w| w == b"[include")
                {
                    return None;
                }
                let (changed, id) = file_id(&meta)?;
                Some((meta.len(), changed, id))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        stamp.push((file, state));
    }
    Some(ConfigStamp(stamp))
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
                memo.layouts.clear();
                memo.blobs.clear();
                memo.subjects.clear();
                memo.commits.clear();
                memo.diffs.clear();
                memo.batches.clear();
                memo.writes.clear();
                memo.objects.clear();
                memo.publishers.clear();
                memo.ancestry.clear();
                memo.merge_bases.clear();
                memo.done.clear();
                memo.readers.clear();
                memo.remotes.clear();
                memo.encodings.clear();
                crate::refs::clear();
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
    crate::batch::trace(serde_json::json!({"event":"adlc_read_phase_ended"}));
    // The writers close too: they hold the write settings that a check can change.
    let writes = MEMO.with_borrow_mut(|memo| std::mem::take(&mut memo.writes));
    drop(writes);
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
        // A config answer outlives the boundary only while no config file changed.
        memo.readers.retain(|_, kept| kept.cross());
        memo.remotes.retain(|_, kept| kept.cross());
        memo.encodings.clear();
        crate::refs::clear();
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

/// Whether a request scope is active and its reads are free to use now. A git command that
/// runs while the memo builds a kept answer, such as a publisher, finds the memo in use and
/// reads without it.
pub(crate) fn free() -> bool {
    MEMO.with(|memo| memo.try_borrow().is_ok_and(|memo| memo.depth > 0))
}

/// Runs `write` with the open writer of `kind` for `repo`, and starts the writer at the first
/// such write of the request. `None` outside a request, when the writer cannot start, and when
/// `write` gets no answer; then the writer closes, and the caller runs one-shot git instead.
pub(crate) fn write_batch<T>(
    repo: &Path,
    kind: crate::write_batch::Kind,
    write: impl FnOnce(&mut crate::write_batch::WriteBatch) -> Option<T>,
) -> Option<T> {
    if !active() {
        return None;
    }
    let key = (repo.to_path_buf(), kind);
    // Take the writer out of the memo: starting one reads the write settings through it.
    let mut writer = match MEMO.with_borrow_mut(|memo| memo.writes.remove(&key)) {
        Some(writer) => writer,
        None => crate::write_batch::WriteBatch::open(repo, kind)?,
    };
    let answer = write(&mut writer);
    if answer.is_some() && active() {
        MEMO.with_borrow_mut(|memo| memo.writes.insert(key, writer));
    }
    answer
}

#[cfg(test)]
pub(crate) fn write_count() -> usize {
    MEMO.with_borrow(|memo| memo.writes.len())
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
    // checked_done_reads_once_and_runs_the_check_without_live_batches pins that ordering.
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

/// The filter and hook scan of `repo` in one form: `checkout` adds the checkout settings.
/// Like [`publisher`], it is a snapshot for one read phase of a request, because the
/// person's check can change config: check boundaries discard it. Outside a request each
/// call scans again. A failed scan is never kept.
pub(crate) fn reader_scan(
    repo: &Path,
    checkout: bool,
    scan: impl FnOnce() -> Result<ReaderScan, crate::Error>,
) -> Result<ReaderScan, crate::Error> {
    if !active() {
        return scan();
    }
    let key = (repo.to_path_buf(), checkout);
    if let Some(kept) =
        MEMO.with_borrow_mut(|memo| memo.readers.get_mut(&key).and_then(|kept| kept.take(repo)))
    {
        return Ok(kept);
    }
    let stamp = config_stamp(repo);
    let fresh = scan()?;
    MEMO.with_borrow_mut(|memo| memo.readers.insert(key, Kept::new(fresh.clone(), stamp)));
    Ok(fresh)
}

/// The names of the remotes of `repo`, as `git remote` lists them. Inside a request, the
/// list is a snapshot for one read phase, like [`reader_scan`]: check boundaries discard
/// it, because the person's check can add or remove a remote. Outside a request, `read`
/// runs on every call. `read` runs git and returns its output. A failure is never kept.
pub fn reuse_remotes<E>(
    repo: &Path,
    read: impl FnOnce() -> Result<String, E>,
) -> Result<Vec<String>, E> {
    let list = |text: String| {
        text.lines()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    if !active() {
        return read().map(list);
    }
    if let Some(kept) =
        MEMO.with_borrow_mut(|memo| memo.remotes.get_mut(repo).and_then(|kept| kept.take(repo)))
    {
        return Ok(kept);
    }
    let stamp = config_stamp(repo);
    let names = list(read()?);
    MEMO.with_borrow_mut(|memo| {
        memo.remotes
            .insert(repo.to_path_buf(), Kept::new(names.clone(), stamp))
    });
    Ok(names)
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

/// The type and bytes of the object `oid` in `repo`, through the request's object batch.
/// `None` outside a request, for a name that is not a full id, and while a deadline holds.
pub(crate) fn any_object(
    repo: &Path,
    oid: &str,
) -> Option<Result<(String, Vec<u8>), crate::Error>> {
    from_batch(repo, oid, |batch| batch.read_any(oid))?.transpose()
}

/// The type and size of the object `oid` in `repo`, through the request's object batch,
/// with the same `None` cases as [`any_object`]. A large object is not kept.
pub(crate) fn object_size(repo: &Path, oid: &str) -> Option<Result<(String, usize), crate::Error>> {
    from_batch(repo, oid, |batch| batch.size(oid))?.transpose()
}

/// Whether the request's object batch keeps the bytes of `oid` in `repo`.
#[cfg(test)]
pub(crate) fn object_kept(repo: &Path, oid: &str) -> bool {
    MEMO.with_borrow(|memo| {
        memo.objects
            .get(repo)
            .is_some_and(|objects| objects.borrow().contains_key(oid))
    })
}

pub(crate) fn message(repo: &Path, oid: &str) -> Option<Result<Option<Vec<u8>>, crate::Error>> {
    let message = from_batch(repo, oid, |batch| batch.message(oid))?;
    Some(message.and_then(|message| match message {
        Some(message) => Ok(utf8_messages(repo)?.then_some(message)),
        None => Ok(None),
    }))
}

/// Whether git prints the commit messages of `repo` as UTF-8: neither
/// `i18n.logOutputEncoding` nor, when that is unset, `i18n.commitEncoding` names another
/// encoding. Like the filter scan, the answer is a snapshot for one read phase, because the
/// person's check can change config. The checkout scan of the filter settings reads the same
/// keys, so a read phase that has that scan needs no other git process for them.
fn utf8_messages(repo: &Path) -> Result<bool, crate::Error> {
    if let Some(utf8) = MEMO.with_borrow(|memo| memo.encodings.get(repo).copied()) {
        return Ok(utf8);
    }
    let scanned = crate::program::GitReader::open_with_settings(repo)
        .ok()
        .and_then(|(reader, _)| reader.utf8_messages());
    let utf8 = match scanned {
        Some(utf8) => utf8,
        None => crate::batch::utf8_output(repo)?,
    };
    if active() {
        MEMO.with_borrow_mut(|memo| memo.encodings.insert(repo.to_path_buf(), utf8));
    }
    Ok(utf8)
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
    // The batch needs the object id width. Read it before the memo is borrowed.
    let width = if MEMO.with_borrow(|memo| memo.batches.contains_key(repo)) {
        None
    } else {
        full_width(repo)
    };
    Some(MEMO.with_borrow_mut(|memo| {
        if !memo.batches.contains_key(repo) {
            let objects = memo.objects.entry(repo.to_path_buf()).or_default().clone();
            memo.batches.insert(
                repo.to_path_buf(),
                crate::batch::Batch::new(repo, objects, width)?,
            );
        }
        let result = read(memo.batches.get_mut(repo).expect("opened batch"));
        if result.is_err() {
            memo.batches.remove(repo);
        }
        result
    }))
}

/// The answer of the request's object batch for the name `name` in `repo`. It opens the batch
/// when the read phase has none. Unlike an object read, a ref read uses the batch also under a
/// deadline: git answers it at once. `None` outside a request, and when the batch cannot
/// start or answer; then the batch closes, and the caller runs git.
pub(crate) fn ask_ref(repo: &Path, name: &str) -> Option<crate::batch::RefAnswer> {
    if !active() {
        return None;
    }
    // The batch needs the object id width. Read it before the memo is borrowed.
    let width = if MEMO.with_borrow(|memo| memo.batches.contains_key(repo)) {
        None
    } else {
        Some(full_width(repo)?)
    };
    // Open the batch outside the borrow: building the reader can run git. A ref read of that
    // git, while the batch opens, runs git itself.
    if let Some(width) = width {
        thread_local! {
            static OPENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        struct Opening;
        impl Drop for Opening {
            fn drop(&mut self) {
                OPENING.set(false);
            }
        }
        if OPENING.replace(true) {
            return None;
        }
        let _opening = Opening;
        let objects = MEMO
            .with_borrow_mut(|memo| memo.objects.entry(repo.to_path_buf()).or_default().clone());
        let batch = crate::batch::Batch::new(repo, objects, Some(width)).ok()?;
        MEMO.with_borrow_mut(|memo| memo.batches.insert(repo.to_path_buf(), batch));
    }
    let (answer, broken) = MEMO.with_borrow_mut(|memo| {
        let answer = memo.batches.get_mut(repo)?.ref_id(name);
        let broken = answer.is_err().then(|| memo.batches.remove(repo));
        Some((answer.ok(), broken))
    })?;
    // Close a broken batch outside the borrow: it waits for its git process to end.
    drop(broken);
    answer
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

/// Whether the request's object batch reads `oid` as a commit. A name that is not a full
/// id, and any read outside a request or with a deadline, is not shown to be one.
fn commit_object(repo: &Path, oid: &str) -> bool {
    active()
        && full_width(repo).is_some_and(|width| oid.len() == width)
        && matches!(any_object(repo, oid), Some(Ok((kind, _))) if kind == "commit")
}

/// Whether `ancestor` is an ancestor of `descendant` in `repo`. Inside a request, the
/// answer for two full ids that git already resolved as commits in this repository is
/// kept: the ancestry of two commit objects cannot change. A commit is its own ancestor
/// without git. `check` runs git. A failure is never kept.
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
    // A commit is its own ancestor: `git merge-base --is-ancestor` says yes for it. The
    // request's object batch can show that a full id names a commit.
    if ancestor == descendant && (key.is_some() || commit_object(repo, ancestor)) {
        return Ok(true);
    }
    let answer = check()?;
    if let Some(key) = key {
        MEMO.with_borrow_mut(|memo| memo.ancestry.insert(key, answer));
    }
    Ok(answer)
}

/// The merge base of `base` and `head` in `repo`, as `git merge-base <base> <head>` prints
/// it. Inside a request, the answer is kept until the next check boundary when git already
/// printed both ids as commits in this repository, the same rule as [`reuse_ancestry`]:
/// the history of two commit objects cannot change within one read phase. Other text, such
/// as a ref name, an abbreviation or a full-width id that git did not print, runs git every
/// time. `read` runs git. A failure is never kept.
pub fn reuse_merge_base<E>(
    repo: &Path,
    base: &str,
    head: &str,
    read: impl FnOnce() -> Result<String, E>,
) -> Result<String, E> {
    let key = (known_commit(repo, base) && known_commit(repo, head))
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
pub(crate) const TREE_DIFF: [&str; 8] = [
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
    // A full id, or a path in the tree of a full id, such as `<id>:.adlc/config.json`.
    let named = |spec: &str| spec.split_once(':').map_or(spec, |(oid, _)| oid).to_owned();
    // Options that change how git prints names, not which objects it reads.
    let mut read = args;
    let mut literal = false;
    while let ["-c", "core.quotePath=false", rest @ ..] | ["--literal-pathspecs", rest @ ..] = read
    {
        literal |= read[0] == "--literal-pathspecs";
        read = rest;
    }
    // A path names the same entries with and without `--literal-pathspecs`, which the
    // read command may add, when it has no pathspec magic.
    let plain = |path: &str| {
        !path.is_empty()
            && (literal || !path.starts_with(':') && !path.contains(['*', '?', '[', '\\']))
    };
    // The object format and the object folder of the repository: no request changes them.
    if let ["rev-parse", "--show-object-format"]
    | [
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ] = read
    {
        return Some((
            repo.to_path_buf(),
            args.iter().map(|s| s.to_string()).collect(),
        ));
    }
    let oids: Vec<String> = match read {
        ["cat-file", "commit" | "blob" | "-t", spec] | ["show", spec] => vec![named(spec)],
        ["ls-tree", options @ .., oid] if listing(options) => vec![(*oid).into()],
        ["ls-tree", options @ .., oid, "--", path] if listing(options) && plain(path) => {
            vec![(*oid).into()]
        }
        ["rev-parse", spec] if spec.contains(':') => vec![named(spec)],
        ["rev-parse", spec] if spec.ends_with("^@") => vec![spec.strip_suffix("^@")?.into()],
        ["rev-parse", "--verify", spec]
        | ["rev-parse", "--verify", "--end-of-options", spec]
        | ["rev-parse", spec] => vec![peeled(spec)?],
        [diff @ .., from, to, "--"] if *diff == TREE_DIFF => vec![(*from).into(), (*to).into()],
        _ => return None,
    };
    // `show` of a bare id formats a commit with config such as log options: keep only
    // a path in a tree.
    if matches!(read, ["show", spec] if !spec.contains(':')) {
        return None;
    }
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

/// Whether `options` of `ls-tree` only choose which entries of the tree it lists and how
/// it prints them. A last `--end-of-options` only marks the object id as no option.
fn listing(options: &[&str]) -> bool {
    let options = options
        .strip_suffix(&["--end-of-options"])
        .unwrap_or(options);
    options.contains(&"-z")
        && options
            .iter()
            .all(|option| matches!(*option, "-z" | "-r" | "-l" | "--name-only" | "--full-tree"))
}

/// The length of a full object id in `repo`: 40 for SHA-1 and 64 for SHA-256.
/// Git names the object format once per request. Without an answer, no read of
/// `repo` is kept.
pub(crate) fn full_width(repo: &Path) -> Option<usize> {
    if let Some(width) = MEMO.with_borrow(|memo| memo.widths.get(repo).copied()) {
        return width;
    }
    let width = crate::git_read_command(repo).ok().and_then(|mut command| {
        let out = crate::git_output(command.args(["rev-parse", "--show-object-format"]), &[])
            .ok()
            .filter(|out| out.status.success())?;
        width_of(out.stdout.strip_suffix(b"\n")?)
    });
    if active() {
        MEMO.with_borrow_mut(|memo| memo.widths.insert(repo.to_path_buf(), width));
    }
    width
}

fn width_of(format: &[u8]) -> Option<usize> {
    match format {
        b"sha1" => Some(40),
        b"sha256" => Some(64),
        _ => None,
    }
}

/// The id of the empty tree in `repo`'s object format: what `git hash-object -t tree
/// --stdin` prints for no input. The id depends only on the object format, which
/// [`full_width`] reads once per request. `None` when git names no format that this tool
/// knows; the caller then asks git.
pub fn empty_tree_id(repo: &Path) -> Option<&'static str> {
    match full_width(repo)? {
        40 => Some("4b825dc642cb6eb9a060e54bf8d69288fbee4904"),
        64 => Some("6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"),
        _ => None,
    }
}

/// The object format of `repo`, `sha1` or `sha256`, as [`full_width`] keeps it. `None`
/// when git named no format that this tool knows.
pub(crate) fn object_format(repo: &Path) -> Option<&'static str> {
    match full_width(repo)? {
        40 => Some("sha1"),
        _ => Some("sha256"),
    }
}

/// Keeps the object format that git printed for `repo`, such as `sha1`, for the rest of the
/// request, so that no later read asks git again. A read that already knows the format, such
/// as the repository lookup, calls it. Outside a request it does nothing.
pub fn note_object_format(repo: &Path, format: &str) {
    if active() {
        let width = width_of(format.as_bytes());
        MEMO.with_borrow_mut(|memo| {
            memo.widths.entry(repo.to_path_buf()).or_insert(width);
        });
    }
}

/// Runs `read` once per request for the checkout at `top`, and gives its output to every
/// later call in the request. Use it only for the layout of a checkout, such as its git
/// folders: a request does not move them. Outside a request, `read` runs on every call. A
/// failure is never kept.
pub fn reuse_layout<E>(top: &Path, read: impl FnOnce() -> Result<String, E>) -> Result<String, E> {
    reuse_layout_read(top, "discover", read)
}

/// Like [`reuse_layout`], for another read of the layout of the checkout at `top`, such as
/// its git folder alone. `kind` names the read: each kind keeps its own answer.
pub fn reuse_layout_read<E>(
    top: &Path,
    kind: &'static str,
    read: impl FnOnce() -> Result<String, E>,
) -> Result<String, E> {
    if !active() {
        return read();
    }
    let key = (top.to_path_buf(), kind);
    if let Some(kept) = MEMO.with_borrow(|memo| memo.layouts.get(&key).cloned()) {
        return Ok(kept);
    }
    let text = read()?;
    MEMO.with_borrow_mut(|memo| memo.layouts.insert(key, text.clone()));
    Ok(text)
}

/// Runs a git read once per request scope when its output depends only on
/// objects that it names by full id: a blob, commit or tree listing, a tree or
/// commit id peeled from a full id, and the raw diff of two full ids. The
/// repository's object format and object folder are kept the same way. Other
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
    // The request's object batch answers most of these reads without a new git process.
    let answered = key
        .as_ref()
        .and_then(|_| crate::object_answer::answer(repo, args, full_width(repo)?));
    let bytes = match answered {
        Some(bytes) => bytes,
        None => read()?,
    };
    if let Some(key) = key {
        MEMO.with_borrow_mut(|memo| memo.outputs.insert(key, bytes.clone()));
    }
    Ok(bytes)
}

/// Like [`reuse_object_output`], for a caller that wants git's whole output. `run` runs git
/// with the hardened reader. A kept or batch answer comes back as a successful output with
/// no stderr. A failed git run comes back as git returned it, and is not kept.
pub fn reuse_object_git<E>(
    repo: &Path,
    args: &[&str],
    run: impl FnOnce() -> Result<std::process::Output, E>,
) -> Result<std::process::Output, E> {
    let mut failed = None;
    let kept = reuse_object_output(repo, args, || match run() {
        Ok(output) if output.status.success() => Ok(output.stdout),
        Ok(output) => {
            failed = Some(output);
            Err(None)
        }
        Err(error) => Err(Some(error)),
    });
    match kept {
        Ok(stdout) => Ok(std::process::Output {
            status: success(),
            stdout,
            stderr: Vec::new(),
        }),
        Err(Some(error)) => Err(error),
        Err(None) => Ok(failed.expect("a failed git run is kept for its caller")),
    }
}

/// The exit status of a process that ended with code 0.
fn success() -> std::process::ExitStatus {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(0)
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
        let bytes = match batch_blobs(repo, &missing) {
            Some(bytes) => bytes,
            None => read(&missing)?,
        };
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

/// The bytes of each blob in `ids` through the request's object batch, or `None` when one
/// of them is not a blob with a full id, so that the caller's own read runs and reports it.
fn batch_blobs(repo: &Path, ids: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
    ids.iter()
        .map(|id| {
            let oid = std::str::from_utf8(id).ok()?;
            match any_object(repo, oid)?.ok()? {
                (kind, bytes) if kind == "blob" => Some(bytes),
                _ => None,
            }
        })
        .collect()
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

    /// The filter and hook scan and the remote list are snapshots for one read phase. A
    /// config change, such as one that a person's check makes, shows after a check boundary
    /// and in the next request.
    #[test]
    fn config_snapshots_last_until_the_next_check_boundary() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let repo = crate::git::fixtures::Repo::new();
        let top = repo.0.as_path();
        let blanks_filter = |form: bool| {
            let reader = if form {
                crate::program::GitReader::open_with_settings(top)
                    .unwrap()
                    .0
            } else {
                crate::program::GitReader::open(top).unwrap()
            };
            reader
                .command()
                .get_envs()
                .any(|(_, value)| value.is_some_and(|v| v == "filter.synthetic.clean"))
        };
        let remotes = || {
            reuse_remotes(top, || {
                Ok::<_, ()>(crate::git::fixtures::git(top, &["remote"]))
            })
            .unwrap()
        };
        let change = |n: usize| {
            crate::git::fixtures::git(top, &["config", "filter.synthetic.clean", "cat"]);
            crate::git::fixtures::git(
                top,
                &[
                    "remote",
                    "add",
                    &format!("r{n}"),
                    "https://example.invalid/r.git",
                ],
            );
        };
        reuse_object_reads(|| {
            for form in [false, true] {
                assert!(!blanks_filter(form));
            }
            assert!(remotes().is_empty());
            change(1);
            for form in [false, true] {
                assert!(!blanks_filter(form), "one read phase keeps its scan");
            }
            assert!(remotes().is_empty(), "one read phase keeps its remote list");
            check_boundary(|| {
                assert!(blanks_filter(false) && blanks_filter(true));
                assert_eq!(remotes(), ["r1"]);
                change(2);
            });
            for form in [false, true] {
                assert!(blanks_filter(form), "a check boundary scans again");
            }
            assert_eq!(remotes(), ["r1", "r2"], "a check boundary lists again");
        });
        change(3);
        assert_eq!(
            remotes(),
            ["r1", "r2", "r3"],
            "outside a request each call reads"
        );
        // With no change to a config file, the list outlives a check boundary. A change, or a
        // config file that includes another, reads again after it.
        let reads = std::cell::Cell::new(0);
        let counted = || {
            reuse_remotes(top, || {
                reads.set(reads.get() + 1);
                Ok::<_, ()>(crate::git::fixtures::git(top, &["remote"]))
            })
            .unwrap()
        };
        reuse_object_reads(|| {
            counted();
            check_boundary(|| assert_eq!(counted().len(), 3));
            assert_eq!(reads.get(), 1, "an unchanged config keeps the list");
            change(4);
            check_boundary(|| assert_eq!(counted().len(), 4));
            assert_eq!(reads.get(), 2, "a changed config reads again");
            crate::git::fixtures::git(top, &["config", "include.path", "extra.config"]);
            check_boundary(counted);
            check_boundary(counted);
            assert_eq!(reads.get(), 4, "an include reads again after each boundary");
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
        // A format that the repository lookup noted needs no git.
        reuse_object_reads(|| {
            note_object_format(&missing, "sha1");
            assert!(ran(&missing, &args) && !ran(&missing, &args));
        });
    }

    /// A read runs once per request only when its output depends on objects that it names
    /// by full id.
    #[test]
    fn object_reads_by_full_id_run_once_per_request() {
        let repo = crate::git::fixtures::Repo::empty();
        let oid = "a".repeat(40);
        let spec = format!("{oid}:.adlc/config.json");
        let rows: [(&str, &[&str], bool); 14] = [
            ("blob at a path", &["cat-file", "blob", &spec], true),
            ("show of a path", &["show", &spec], true),
            (
                "entry at a path",
                &["ls-tree", "-z", &oid, "--", ".adlc"],
                true,
            ),
            (
                "quoted listing",
                &["-c", "core.quotePath=false", "ls-tree", "-r", "-z", &oid],
                true,
            ),
            (
                "literal pattern",
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "-l",
                    "-z",
                    &oid,
                    "--",
                    "*.rs",
                ],
                true,
            ),
            ("pattern", &["ls-tree", "-z", &oid, "--", "*.rs"], false),
            ("show of a commit", &["show", &oid], false),
            ("listing without -z", &["ls-tree", &oid], false),
            (
                "listing with a format",
                &["ls-tree", "-z", "--format=%(path)", &oid],
                false,
            ),
            (
                "a ref",
                &["cat-file", "blob", "HEAD:.adlc/config.json"],
                false,
            ),
            (
                "listing after the end of options",
                &[
                    "ls-tree",
                    "-r",
                    "-z",
                    "--name-only",
                    "--end-of-options",
                    &oid,
                ],
                true,
            ),
            (
                "end of options before an option",
                &["ls-tree", "--end-of-options", "-z", &oid],
                false,
            ),
            (
                "object folder",
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "objects",
                ],
                true,
            ),
            (
                "index path",
                &["rev-parse", "--path-format=absolute", "--git-path", "index"],
                false,
            ),
        ];
        for (name, args, kept) in rows {
            reuse_object_reads(|| {
                assert!(ran(&repo.0, args), "{name}: the first read runs");
                assert_eq!(!ran(&repo.0, args), kept, "{name}");
            });
        }
        // The object format that the request knows answers without git, the first time too.
        reuse_object_reads(|| {
            let args = ["rev-parse", "--show-object-format"];
            assert!(
                !ran(&repo.0, &args) && !ran(&repo.0, &args),
                "object format"
            );
        });
    }

    /// The empty tree id needs no git start in a request, and it is the id that git
    /// computes in each object format.
    #[test]
    fn the_empty_tree_id_is_the_one_that_git_computes() {
        let owner = crate::git::fixtures::Repo::empty();
        for format in ["sha1", "sha256"] {
            let repo = crate::git::fixtures::Repo(owner.0.join(format));
            std::fs::create_dir(&repo.0).unwrap();
            crate::git::fixtures::git(
                &repo.0,
                &["init", "--quiet", &format!("--object-format={format}")],
            );
            let mut command = crate::git_read_command(&repo.0).unwrap();
            let out =
                crate::git_output(command.args(["hash-object", "-t", "tree", "--stdin"]), &[])
                    .unwrap();
            assert!(out.status.success(), "{format}");
            let expected = String::from_utf8(out.stdout).unwrap();
            assert_eq!(empty_tree_id(&repo.0), Some(expected.trim()), "{format}");
            reuse_object_reads(|| {
                assert_eq!(empty_tree_id(&repo.0), Some(expected.trim()), "{format}");
                // The request keeps the object format, so a second read starts no git.
                assert!(
                    MEMO.with_borrow(|memo| memo.widths.contains_key(&repo.0)),
                    "{format}"
                );
            });
        }
    }
}
