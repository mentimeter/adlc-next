//! Mutants in worker copies of the tree (contract, "Mutation: parallel workers").
//!
//! Each worker writes its mutants in its own copy of the source snapshot, with its own
//! restore journal, so this module never writes the builder's tree. A worker decides only a
//! `killed`, `survived` or `unviable` outcome, with the same runner as the sequential loop.
//! Anything else leaves the mutant `pending`, and the sequential loop decides it.
use super::*;
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

/// An installed folder that the worker copies share by links, relative to the tree, and the
/// entries that each worker gets as its own empty folder instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SharedFolder {
    pub at: String,
    pub own: Vec<String>,
}

/// The outcomes that a worker may decide. A `timeout` can come from the load of the other
/// workers, so the sequential loop runs that mutant again.
const DECIDED: [&str; 3] = ["killed", "survived", "unviable"];

/// The outcomes that the load of the other workers could cause: a worker keeps one only
/// when the mutant gives it again while no other worker runs a test.
const CONFIRMED_ALONE: [&str; 2] = ["killed", "unviable"];

/// The parent folder of one run's worker copies: a folder in the system temporary folder,
/// named from the run's mutation state folder. Test runners such as Jest ignore every file
/// under a `.git` folder, which holds the run's state, so the copies cannot live there.
pub(crate) fn run_parent(state: &Path) -> PathBuf {
    let digest = Sha256::digest(state.as_os_str().as_encoded_bytes());
    let name = adlc_evidence::lower_hex(&digest);
    // scratch: allow: the step makes worker copies here at run time, not a test folder; clean removes them.
    std::env::temp_dir().join(format!(
        "{}{}",
        adlc_paths::scratchpad::MUTANT_WORKERS_PREFIX,
        &name[..16]
    ))
}

/// The file in the mutation state that names the folder of the current worker copies.
pub(crate) const RECORD: &str = "workers.json";

/// Whether `dir` is a real folder, not a link, that the owner of `state` owns and that
/// only that owner can enter.
#[cfg(unix)]
pub(crate) fn private_and_ours(dir: &Path, state: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (Ok(dir), Ok(state)) = (fs::symlink_metadata(dir), fs::metadata(state)) else {
        return false;
    };
    dir.is_dir()
        && !dir.file_type().is_symlink()
        && dir.uid() == state.uid()
        && dir.permissions().mode() & 0o077 == 0
}

#[cfg(not(unix))]
pub(crate) fn private_and_ours(_: &Path, _: &Path) -> bool {
    false
}

pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Makes a new folder for this call's worker copies, as `mkdtemp` does: a new random name
/// in the run's parent folder, which only the owner can enter. A parent that is a link,
/// that another user owns or that others can enter is refused, never reused. The state
/// records the new folder before it exists, so a later call can remove it.
fn new_root(state: &Path) -> Option<PathBuf> {
    let parent = run_parent(state);
    match private_dir(&parent) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    if !private_and_ours(&parent, state) {
        return None;
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut seed = Sha256::new();
    seed.update(format!(
        "{:?}{}{}",
        adlc_base::clock::system_now(),
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let name = adlc_evidence::lower_hex(&seed.finalize());
    let root = parent.join(&name[..16]);
    let record = json!({"root": root.to_str()?}).to_string();
    adlc_evidence::write_atomic(&state.join(RECORD), record.as_bytes()).ok()?;
    private_dir(&root).ok()?;
    Some(root)
}

/// Removes the worker copies that the state records, and any other folder in the run's
/// parent folder when that parent is ours. A missing folder is not an error. This never
/// follows a link.
pub(crate) fn clean(state: &Path) -> std::io::Result<()> {
    let parent = run_parent(state);
    let record = state.join(RECORD);
    if let Ok(bytes) = fs::read(&record)
        && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        && let Some(root) = value["root"].as_str().map(Path::new)
        && root.parent() == Some(parent.as_path())
    {
        remove(root)?;
    }
    if private_and_ours(&parent, state) {
        for entry in fs::read_dir(&parent)? {
            remove(&entry?.path())?;
        }
    }
    match fs::remove_file(&record) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub(crate) struct Batch<'a> {
    pub top: &'a Path,
    pub state: &'a Path,
    /// The folder for the workers' test logs.
    pub logs: &'a Path,
    pub command: &'a str,
    pub related: &'a BTreeMap<String, String>,
    pub passed_tests: &'a BTreeMap<String, Arc<BTreeSet<String>>>,
    pub packs: &'a [Pack],
    pub deadline: Instant,
    pub timeout: Duration,
    pub workers: usize,
    /// The tracked and untracked files that each worker copies, relative to `top`.
    pub paths: &'a [String],
    /// Mutants with a recheck or covering-tests plan. They stay on the sequential path.
    pub sequential: &'a BTreeSet<String>,
    /// Tests make this worker panic before its first mutant.
    #[cfg(test)]
    pub crash: Option<usize>,
}

struct Shared<'m> {
    mutants: &'m mut [Mutant],
    queue: VecDeque<usize>,
    decided: Vec<usize>,
    stop: bool,
    error: Option<MutatorError>,
}

fn lock<'a, 'm>(shared: &'a Mutex<Shared<'m>>) -> std::sync::MutexGuard<'a, Shared<'m>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the pack that owns the mutant's file allows workers and the mutant has no plan
/// that needs the sequential loop.
fn eligible(batch: &Batch<'_>, mutant: &Mutant) -> bool {
    mutant.outcome == "pending"
        && !batch.sequential.contains(&mutant.id)
        && batch
            .packs
            .iter()
            .find(|pack| pack.owns(&mutant.file))
            .is_some_and(|pack| pack.mutation.parallel.is_some())
}

/// The `mutation.workers` setting of the repository config at the run base, so a change
/// during the run cannot raise it. A base without the config means 1.
pub(crate) fn workers_at_base(top: &Path, base: &str) -> Result<usize, PackError> {
    const CONFIG: &str = ".adlc/config.json";
    if !changes::existed_at_base(top, base, CONFIG)? {
        return Ok(1);
    }
    let out = changes::git(top, &["cat-file", "blob", &format!("{base}:{CONFIG}")])?;
    if !out.status.success() {
        return Err(error(format!(
            "Cannot read {CONFIG} at the run base: {}",
            changes::git_stopped(&out)
        )));
    }
    let text = String::from_utf8(out.stdout)
        .map_err(|_| error(format!("{CONFIG} at the run base is not UTF-8.")))?;
    config::mutation_workers_from(&text)
}

/// The paths of the tracked and untracked files under `top`, as Git lists them.
pub(crate) fn source_paths(top: &Path) -> Option<Vec<String>> {
    let listed = changes::visible_paths(top).ok()?;
    listed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8(path.to_vec()).ok())
        .collect()
}

/// Runs the eligible pending mutants in worker copies of the tree. Returns how many it
/// decided. Without two workers and two eligible mutants, it does nothing.
pub(crate) fn run(batch: &Batch<'_>, mutants: &mut [Mutant]) -> Result<usize, PackError> {
    let queue = (0..mutants.len())
        .filter(|&index| eligible(batch, &mutants[index]))
        .collect::<VecDeque<_>>();
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let workers = batch.workers.min(queue.len()).min(cores);
    // Links to the shared folders need Unix symbolic links.
    if !cfg!(unix) || workers < 2 {
        return Ok(0);
    }
    if !links_stay_inside(batch.top, batch.paths) || clean(batch.state).is_err() {
        return Ok(0);
    }
    let Some(root) = new_root(batch.state) else {
        return Ok(0);
    };
    let modules = shared_folders(batch.top, batch.paths, batch.packs);
    let before = fingerprint(batch.top, &modules);
    let originals = mutants.to_vec();
    let shared = Mutex::new(Shared {
        mutants,
        queue,
        decided: Vec::new(),
        stop: false,
        error: None,
    });
    // A worker holds this shared while it runs a test, and alone while it confirms one.
    let alone = RwLock::new(());
    let joined = std::thread::scope(|scope| {
        let handles = (0..workers)
            .map(|n| {
                let (root, modules, shared, alone) = (&root, &modules, &shared, &alone);
                // A worker runs for the same call, so it keeps the call's slots.
                scope.spawn(crate::command::slots::carried(move || {
                    crate::trace::recording(|| {
                        worker(batch, n, root, modules, shared, alone);
                    })
                }))
            })
            .collect::<Vec<_>>();
        // Joining each handle turns a worker's panic into an error here, so the scope
        // does not panic.
        handles
            .into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect::<Vec<_>>()
    });
    for (_, trace) in joined.into_iter().flatten() {
        crate::trace::absorb_commands(trace);
    }
    let removed = clean(batch.state);
    let shared = shared.into_inner().unwrap_or_else(PoisonError::into_inner);
    if let Some(error) = shared.error {
        return Err(engine_error(error));
    }
    let mut decided = shared.decided;
    // A write into a shared folder could have changed another worker's verdict.
    // Then the sequential loop decides each of these mutants again.
    if removed.is_err() || fingerprint(batch.top, &modules) != before {
        for &index in &decided {
            shared.mutants[index] = originals[index].clone();
        }
        decided.clear();
        save(batch.state, shared.mutants).map_err(engine_error)?;
    }
    Ok(decided.len())
}

/// Whether the sequential loop may start the next pending mutant after the workers
/// decided some: the time left must not be shorter than the longest finished time of a
/// mutant with its test command.
pub(crate) fn time_for_next(mutants: &[Mutant], runner: &impl Runner, deadline: Instant) -> bool {
    let Some(next) = mutants.iter().find(|m| m.outcome == "pending") else {
        return true;
    };
    let left = deadline.saturating_duration_since(adlc_base::clock::now());
    let command = runner.test_command(&next.file).map(|(command, _)| command);
    !left.is_zero()
        && adlc_mutator::expected(mutants, command).is_none_or(|longest| left >= longest)
}

/// The next mutant for a worker, under the same time rule as the sequential loop: no
/// mutant starts without time left, and after a mutant finished in this call, none starts
/// when the time left is shorter than the longest finished time with its test command.
fn next(batch: &Batch<'_>, shared: &Mutex<Shared<'_>>) -> Option<(usize, Mutant)> {
    let mut shared = lock(shared);
    if shared.stop {
        return None;
    }
    let index = *shared.queue.front()?;
    let file = &shared.mutants[index].file;
    let command = batch
        .related
        .get(file)
        .map_or(batch.command, String::as_str);
    let left = batch
        .deadline
        .saturating_duration_since(adlc_base::clock::now());
    if left.is_zero()
        || (!shared.decided.is_empty()
            && adlc_mutator::expected(shared.mutants, Some(command))
                .is_some_and(|longest| left < longest))
    {
        shared.stop = true;
        return None;
    }
    shared.queue.pop_front();
    Some((index, shared.mutants[index].clone()))
}

fn worker(
    batch: &Batch<'_>,
    n: usize,
    root: &Path,
    modules: &[SharedFolder],
    shared: &Mutex<Shared<'_>>,
    alone: &RwLock<()>,
) {
    let together = || alone.read().unwrap_or_else(PoisonError::into_inner);
    let by_itself = || alone.write().unwrap_or_else(PoisonError::into_inner);
    let dir = root.join(n.to_string());
    let tree = dir.join("tree");
    if copy(batch.top, &tree, batch.paths, modules).is_err() {
        return;
    }
    // Each mutant must leave the copy as it was: the mutated file restored, no other file
    // changed and no new file outside the runner's own cache folders.
    let Ok(start) = snapshot(&tree, modules) else {
        return;
    };
    let unchanged = || snapshot(&tree, modules).is_ok_and(|now| now == start);
    let log = batch.logs.join(format!("worker-{n}/test.log"));
    let mut runner = CommandRunner {
        // A worker runs mutants in its own copy of the source, the classic way.
        switched: None,
        top: &tree,
        command: batch.command,
        related: batch.related.clone(),
        packs: batch.packs,
        log: Some(log.clone()),
        setup_error: None,
        killing_file: None,
        syntax_check: None,
        rechecks: incremental::Rechecks {
            limit: batch.timeout,
            deadline: Some(batch.deadline),
            ..Default::default()
        },
        decided_by: None,
        killing_test: None,
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: batch.passed_tests.clone(),
    };
    // The test commands that passed unmutated in this copy.
    let mut ready = BTreeSet::new();
    while let Some((index, mutant)) = next(batch, shared) {
        #[cfg(test)]
        if batch.crash == Some(n) {
            lock(shared).queue.push_front(index);
            panic!("synthetic crash of worker {n}");
        }
        let command = runner
            .test_command(&mutant.file)
            .map_or(batch.command, |(command, _)| command)
            .to_owned();
        if !ready.contains(&command) {
            let check = || {
                let limit = batch.timeout.min(time_left(batch.deadline));
                !limit.is_zero()
                    && run_tests(&tree, &command, limit, Kind::Mutant, Some(log.clone()))
                        .is_ok_and(|ran| ran.exit == Exit::Code(0))
            };
            // A failure under the load of the other workers counts only when the
            // command fails again alone.
            let passed = {
                let _shared = together();
                check()
            } || {
                let _alone = by_itself();
                check()
            };
            if !passed || !unchanged() {
                // This copy does not pass like the builder's tree. Another worker or the
                // sequential loop takes the mutant.
                lock(shared).queue.push_front(index);
                return;
            }
            ready.insert(command);
        }
        let pending = mutant.clone();
        let mut run_one = |mutant: Mutant| {
            let mut one = [mutant];
            let ran = adlc_mutator::run(
                &tree,
                &dir.join("state"),
                &mut one,
                batch.deadline,
                batch.timeout,
                &mut runner,
            );
            let [mutant] = one;
            // An error or a changed copy decides nothing.
            (ran.is_ok() && unchanged()).then_some(mutant)
        };
        let ran = {
            let _shared = together();
            run_one(mutant)
        };
        let Some(mut mutant) = ran else {
            // This copy runs no more mutants.
            return;
        };
        if CONFIRMED_ALONE.contains(&mutant.outcome.as_str()) {
            // The load of the other workers can fail a test, so a kill or an unviable
            // mutant counts only when the same run gives it again alone.
            let first = mutant.outcome.clone();
            let again = {
                let _alone = by_itself();
                run_one(pending)
            };
            let Some(again) = again else {
                return;
            };
            if again.outcome != first {
                // The sequential loop decides this mutant.
                continue;
            }
            mutant = again;
        }
        if DECIDED.contains(&mutant.outcome.as_str()) {
            let mut shared = lock(shared);
            shared.mutants[index] = mutant;
            shared.decided.push(index);
            if let Err(error) = save(batch.state, shared.mutants) {
                shared.error = Some(error);
                shared.stop = true;
                return;
            }
            // Only a decided mutant is reported; the sequential loop reports the others.
            super::report_survivor(&shared.mutants[index]);
        }
    }
}

/// Saves the mutants into the call's `result.json`, as the sequential loop does after
/// each mutant.
pub(crate) fn save(state: &Path, mutants: &[Mutant]) -> Result<(), MutatorError> {
    let error = |e: String| MutatorError::new(format!("Cannot save the mutation result: {e}."));
    let mut result = match fs::read(state.join("result.json")) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|e| error(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(error(e.to_string())),
    };
    result["mutants"] = serde_json::to_value(mutants).map_err(|e| error(e.to_string()))?;
    adlc_mutator::save(state, &result)
}

/// Removes a folder and what it holds. A missing folder is not an error.
fn remove(root: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(root) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The installed folders that the packs that allow workers name, next to their listed
/// manifest files or at the top of the tree.
pub(crate) fn shared_folders(top: &Path, paths: &[String], packs: &[Pack]) -> Vec<SharedFolder> {
    let mut folders = Vec::new();
    for spec in packs
        .iter()
        .filter_map(|pack| pack.mutation.parallel.as_ref()?.shared.as_ref())
    {
        let suffix = format!("/{}", spec.next_to);
        let dirs = std::iter::once("").chain(paths.iter().filter_map(|path| {
            if *path == spec.next_to {
                Some("")
            } else {
                path.strip_suffix(&suffix)
            }
        }));
        for dir in dirs {
            let at = if dir.is_empty() {
                spec.dir.clone()
            } else {
                format!("{dir}/{}", spec.dir)
            };
            if top.join(&at).is_dir() && !folders.iter().any(|f: &SharedFolder| f.at == at) {
                folders.push(SharedFolder {
                    at,
                    own: spec.own_dirs.clone(),
                });
            }
        }
    }
    folders.sort_by(|a, b| a.at.cmp(&b.at));
    folders
}

/// Copies the listed files into `tree` and gives each shared folder its own folder of
/// links to the shared entries, with its own empty cache folders.
pub(crate) fn copy(
    top: &Path,
    tree: &Path,
    paths: &[String],
    modules: &[SharedFolder],
) -> std::io::Result<()> {
    let top = top.canonicalize()?;
    fs::create_dir_all(tree)?;
    for path in paths {
        // Only a plain relative path stays inside the copy. Git lists no other kind, and
        // the copy takes no chances.
        if !plain_relative(path) {
            continue;
        }
        let from = top.join(path);
        // A listed file that the change deleted is not in the tree.
        let Ok(meta) = fs::symlink_metadata(&from) else {
            continue;
        };
        let to = tree.join(path);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&from)?;
            if !stays_inside(path, &target) {
                return Err(std::io::Error::other(
                    "a tracked link points outside the tree",
                ));
            }
            link(&target, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to)?;
        }
    }
    link_shared(&top, tree, modules)
}

/// Gives each shared folder in `tree` its own folder of links to the entries of the same
/// folder in `top`, with its own empty cache folders. A folder that `tree` already has
/// stays as it is.
pub(crate) fn link_shared(
    top: &Path,
    tree: &Path,
    modules: &[SharedFolder],
) -> std::io::Result<()> {
    for folder in modules {
        let own = tree.join(&folder.at);
        if fs::symlink_metadata(&own).is_ok() {
            continue;
        }
        fs::create_dir_all(&own)?;
        for entry in fs::read_dir(top.join(&folder.at))? {
            let entry = entry?;
            let name = entry.file_name();
            if folder.own.iter().any(|cache| name == cache.as_str()) {
                fs::create_dir(own.join(&name))?;
            } else {
                link(&entry.path(), &own.join(&name))?;
            }
        }
    }
    Ok(())
}

/// Whether the link at `path`, relative to the tree, with `target` resolves to a place
/// inside the tree. An absolute target, or one that climbs above the tree, does not.
fn stays_inside(path: &str, target: &Path) -> bool {
    use std::path::Component;
    let mut depth = path.split('/').count().saturating_sub(1);
    for part in target.components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    true
}

/// Whether every tracked link in `paths` stays inside the tree. Otherwise no worker runs,
/// so a copy never holds a link into the builder's tree.
fn links_stay_inside(top: &Path, paths: &[String]) -> bool {
    paths.iter().all(|path| {
        let from = top.join(path);
        match fs::symlink_metadata(&from) {
            Ok(meta) if meta.file_type().is_symlink() => fs::read_link(&from)
                .is_ok_and(|target| plain_relative(path) && stays_inside(path, &target)),
            _ => true,
        }
    })
}

/// Whether `path` is relative, with no empty, `.` or `..` part and no backslash or colon.
fn plain_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| !["", ".", ".."].contains(&part))
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(not(unix))]
fn link(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("worker copies need symbolic links"))
}

/// One entry of a worker copy: a folder, a link with its target, or a file with the
/// digest of its bytes and whether it may run.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Dir,
    Link(PathBuf),
    File(Vec<u8>, bool),
}

/// Every entry of a worker copy, without following links. The contents of the worker's
/// own cache folders do not count.
pub(crate) fn snapshot(
    tree: &Path,
    modules: &[SharedFolder],
) -> std::io::Result<BTreeMap<PathBuf, Entry>> {
    fn walk(
        dir: &Path,
        caches: &BTreeSet<PathBuf>,
        into: &mut BTreeMap<PathBuf, Entry>,
    ) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                into.insert(path.clone(), Entry::Link(fs::read_link(&path)?));
            } else if kind.is_dir() {
                into.insert(path.clone(), Entry::Dir);
                if !caches.contains(&path) {
                    walk(&path, caches, into)?;
                }
            } else {
                #[cfg(unix)]
                let runs =
                    std::os::unix::fs::PermissionsExt::mode(&entry.metadata()?.permissions())
                        & 0o111
                        != 0;
                #[cfg(not(unix))]
                let runs = false;
                let digest = Sha256::digest(fs::read(&path)?).to_vec();
                into.insert(path.clone(), Entry::File(digest, runs));
            }
        }
        Ok(())
    }
    let caches = modules
        .iter()
        .flat_map(|folder| folder.own.iter().map(|own| tree.join(&folder.at).join(own)))
        .collect();
    let mut entries = BTreeMap::new();
    walk(tree, &caches, &mut entries)?;
    Ok(entries)
}

type Fingerprint = Vec<(PathBuf, Option<SystemTime>, Option<SystemTime>)>;

/// The names and modified times of each shared folder, its entries and the
/// entries of its scope folders. A file that a worker adds, removes or renames at these
/// levels changes it.
fn fingerprint(top: &Path, modules: &[SharedFolder]) -> Fingerprint {
    fn entries(dir: &Path, into: &mut Fingerprint, depth: usize) {
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        let mut paths = read
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect::<Vec<_>>();
        paths.sort();
        for path in paths {
            let own = fs::symlink_metadata(&path).and_then(|m| m.modified()).ok();
            let target = fs::metadata(&path).and_then(|m| m.modified()).ok();
            into.push((path.clone(), own, target));
            let scope = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('@'));
            if depth == 0 && scope {
                entries(&path, into, 1);
            }
        }
    }
    let mut print = Vec::new();
    for folder in modules {
        let shared = top.join(&folder.at);
        let time = fs::metadata(&shared).and_then(|m| m.modified()).ok();
        print.push((shared.clone(), time, time));
        entries(&shared, &mut print, 0);
    }
    print
}
