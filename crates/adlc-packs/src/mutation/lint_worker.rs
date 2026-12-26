//! New-test lint for the mutation step, run in a child process that the core can kill.
//!
//! The parent selects the files and records progress. The worker prepares the linters, reads
//! the files and runs the rules. It reports each clean file on stdout, one JSON object per
//! line. The parent kills the worker's process group when the time runs out. So a grammar
//! compile, a file read or a text rule that does not stop cannot hold the step past its
//! deadline, and a killed worker cannot leave a partial record.
use crate::{PackError, manifest, test_record};
use adlc_lint::{Doc, Grammar};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{OnceLock, mpsc},
    time::{Duration, Instant},
};

/// The hidden verb that starts the worker. The `adlc-next` binary forwards it here.
pub const LINT_WORKER_VERB: &str = "lint-worker";

/// Builds the command that starts a worker of the same binary.
pub type WorkerCommand = fn() -> std::io::Result<Command>;

static WORKER: OnceLock<WorkerCommand> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_WORKER: std::cell::Cell<Option<WorkerCommand>> = const { std::cell::Cell::new(None) };
    static TEST_HOLD: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
    static LAST_WORKER_PID: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Make the mutation step lint new tests in a child of this binary, started with
/// [`LINT_WORKER_VERB`]. Without this call, lint runs in process and has no hard bound.
pub fn use_lint_worker(command: WorkerCommand) {
    let _ = WORKER.set(command);
}

/// The worker command of the running binary.
pub fn current_binary_worker() -> std::io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg(LINT_WORKER_VERB);
    Ok(command)
}

#[cfg(test)]
pub(crate) fn set_test_worker(command: Option<WorkerCommand>) {
    TEST_WORKER.with(|worker| worker.set(command));
}

/// Make the test worker block forever at `point` (`prepare`, `lint` or `read`) for `path`.
#[cfg(test)]
pub(crate) fn set_test_hold(hold: Option<(&str, &str)>) {
    TEST_HOLD.with(|cell| *cell.borrow_mut() = hold.map(|(a, b)| (a.into(), b.into())));
}

#[cfg(test)]
pub(crate) fn last_worker_pid() -> Option<u32> {
    LAST_WORKER_PID.with(std::cell::Cell::get)
}

pub(crate) fn worker_command() -> Option<WorkerCommand> {
    #[cfg(test)]
    if let Some(command) = TEST_WORKER.with(std::cell::Cell::get) {
        return Some(command);
    }
    WORKER.get().copied()
}

/// One lint document and the pack whose embedded assets hold its grammars.
pub(crate) struct GroupDoc {
    pub pack: String,
    pub doc: Doc,
}

/// Files that share one prepared linter.
pub(crate) struct Group {
    pub docs: Vec<GroupDoc>,
    /// Every new test of the group, so the prepared linter loads each grammar they need.
    pub selectors: Vec<String>,
}

pub(crate) struct File {
    pub path: String,
    pub digest: String,
    pub group: usize,
    /// The one-based lines that mutation added to a test of the run base. `None` lints
    /// every line of a new test.
    pub added: Option<BTreeSet<usize>>,
}

impl File {
    /// What `lint-clean.json` keeps for a clean file: its digest, and its added lines when
    /// only those were linted.
    pub fn clean_record(&self) -> String {
        match &self.added {
            None => self.digest.clone(),
            Some(lines) => format!(
                "{} lines {}",
                self.digest,
                lines
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }
}

/// The new tests that have no clean record for their current bytes.
pub(crate) struct Work {
    pub top: PathBuf,
    pub groups: Vec<Group>,
    pub files: Vec<File>,
    #[cfg(test)]
    pub hold: Option<(String, String)>,
}

pub(crate) enum End {
    Done,
    Cut,
}

/// What the lint loop reports, and the reserve it must respect.
pub(crate) trait Sink {
    fn file(&mut self, path: &str);
    /// True when a call that recorded a clean file has less than the handoff reserve left.
    fn reserve_spent(&self) -> bool;
    fn clean(&mut self, file: &File) -> Result<(), PackError>;
}

#[cfg(test)]
fn hold(work: &Work, point: &str, path: &str) {
    if work
        .hold
        .as_ref()
        .is_some_and(|(at, file)| at == point && file == path)
    {
        let _ = std::fs::write(work.top.join(".git/lint-worker-held"), point);
        loop {
            std::thread::park();
        }
    }
}

/// Lint each file in order. `reserve` is when a call that recorded a clean file must stop
/// preparing new linters.
pub(crate) fn lint_files(
    work: &Work,
    deadline: Instant,
    reserve: Instant,
    sink: &mut dyn Sink,
) -> Result<End, PackError> {
    let mut prepared = BTreeMap::<usize, crate::lint::PreparedNewTests>::new();
    let mut linted = false;
    let stop = |linted: bool, sink: &dyn Sink| {
        adlc_base::clock::now() >= deadline || (linted && sink.reserve_spent())
    };
    for file in &work.files {
        sink.file(&file.path);
        if stop(linted, sink) {
            return Ok(End::Cut);
        }
        let path = &file.path;
        test_record::no_symlink(&work.top, path).map_err(|_| {
            PackError::new(
                format!("New test `{path}` has a symlink or cannot be inspected."),
                "Replace the symlink or make the test path readable, then call done again.",
            )
        })?;
        let linter = match prepared.entry(file.group) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                if stop(linted, sink) {
                    return Ok(End::Cut);
                }
                let group = &work.groups[file.group];
                let docs = group.docs.iter().map(|entry| entry.doc.clone()).collect();
                let preparation_deadline = if linted {
                    reserve.min(deadline)
                } else {
                    deadline
                };
                #[cfg(test)]
                hold(work, "prepare", path);
                let Some(linter) =
                    crate::lint::prepare_new_tests(docs, &group.selectors, preparation_deadline)?
                else {
                    return Ok(End::Cut);
                };
                entry.insert(linter)
            }
        };
        #[cfg(test)]
        hold(work, "lint", path);
        let report = crate::lint::run_new_test(
            &work.top,
            linter,
            path,
            &file.digest,
            file.added.as_ref(),
            deadline,
        )?;
        if report.cut.is_some() {
            return Ok(End::Cut);
        }
        if let Some(message) = crate::lint::failure(&report) {
            return Err(
                PackError::new(message, "Fix the new test files, then call done again.")
                    .with_cause("lint-failed"),
            );
        }
        #[cfg(test)]
        if super::GROW_TEST_AFTER_LINT.with(std::cell::Cell::get) {
            std::fs::OpenOptions::new()
                .write(true)
                .open(work.top.join(path))
                .unwrap()
                .set_len(adlc_lint::Limits::default().text_bytes as u64 + 1)
                .unwrap();
        }
        #[cfg(test)]
        hold(work, "read", path);
        let Some(bytes) = crate::lint::read_new_test(&work.top, path, deadline)? else {
            return Ok(End::Cut);
        };
        if adlc_evidence::lower_hex(&Sha256::digest(bytes)) != file.digest {
            return Err(PackError::new(
                format!("New test `{path}` changed while lint ran."),
                "Fix the pack or restore the affected files, then call done again.",
            )
            .with_cause("code-changed"));
        }
        if adlc_base::clock::now() >= deadline {
            return Ok(End::Cut);
        }
        sink.clean(file)?;
        linted = true;
    }
    if stop(linted, sink) {
        return Ok(End::Cut);
    }
    Ok(End::Done)
}

fn worker_error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Call done again. If this repeats, reinstall adlc-next so one binary runs the whole call.",
    )
}

// Causes the worker can report. Any other cause is dropped, never invented.
fn known_cause(cause: &str) -> Option<&'static str> {
    ["lint-failed", "code-changed"]
        .into_iter()
        .find(|known| *known == cause)
}

fn request(work: &Work, deadline: Duration, reserve: Duration) -> Value {
    let groups = work
        .groups
        .iter()
        .map(|group| {
            let docs = group
                .docs
                .iter()
                .map(|entry| {
                    let grammars = entry
                        .doc
                        .grammars
                        .iter()
                        .map(|grammar| {
                            json!({
                                "name": grammar.name,
                                "files": grammar.files,
                                "sha256": adlc_evidence::lower_hex(&Sha256::digest(&grammar.bytes)),
                            })
                        })
                        .collect::<Vec<_>>();
                    json!({
                        "pack": entry.pack,
                        "source": entry.doc.source,
                        "text": entry.doc.text,
                        "files": entry.doc.files,
                        "grammars": grammars,
                    })
                })
                .collect::<Vec<_>>();
            json!({"docs": docs, "selectors": group.selectors})
        })
        .collect::<Vec<_>>();
    let files = work
        .files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "digest": file.digest,
                "group": file.group,
                "added": file.added,
            })
        })
        .collect::<Vec<_>>();
    #[allow(unused_mut)]
    let mut request = json!({
        "version": crate::binary_version(),
        "deadlineMs": deadline.as_millis() as u64,
        "reserveMs": reserve.as_millis() as u64,
        "groups": groups,
        "files": files,
    });
    #[cfg(test)]
    if let Some((point, path)) = TEST_HOLD.with(|cell| cell.borrow().clone()) {
        request["hold"] = json!({"point": point, "path": path});
    }
    request
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn parse(input: &[u8], top: PathBuf) -> Result<(Work, Duration, Duration), PackError> {
    let bad = || worker_error("The lint worker received an unreadable request.");
    let request: Value = serde_json::from_slice(input).map_err(|_| bad())?;
    if request["version"] != crate::binary_version() {
        return Err(worker_error(
            "The lint worker is a different adlc-next version from the core that started it.",
        ));
    }
    let millis = |name: &str| request[name].as_u64().map(Duration::from_millis);
    let deadline = millis("deadlineMs").ok_or_else(bad)?;
    let reserve = millis("reserveMs").ok_or_else(bad)?;
    let mut groups = Vec::new();
    for group in request["groups"].as_array().ok_or_else(bad)? {
        let mut docs = Vec::new();
        for doc in group["docs"].as_array().ok_or_else(bad)? {
            let pack = doc["pack"].as_str().ok_or_else(bad)?;
            let mut grammars = Vec::new();
            for grammar in doc["grammars"].as_array().ok_or_else(bad)? {
                let name = grammar["name"].as_str().ok_or_else(bad)?;
                // Grammars come from the binary's own embedded assets, checked by digest.
                let bytes = manifest::builtin_file(pack, name)
                    .filter(|bytes| {
                        grammar["sha256"] == adlc_evidence::lower_hex(&Sha256::digest(bytes))
                    })
                    .ok_or_else(|| {
                        worker_error(format!(
                            "The lint worker has no matching grammar `{pack}/{name}`."
                        ))
                    })?;
                grammars.push(Grammar {
                    name: name.into(),
                    files: strings(&grammar["files"]).ok_or_else(bad)?,
                    bytes: bytes.to_vec(),
                });
            }
            docs.push(GroupDoc {
                pack: pack.into(),
                doc: Doc {
                    source: doc["source"].as_str().ok_or_else(bad)?.into(),
                    text: doc["text"].as_str().ok_or_else(bad)?.into(),
                    files: strings(&doc["files"]).ok_or_else(bad)?,
                    grammars,
                },
            });
        }
        groups.push(Group {
            docs,
            selectors: strings(&group["selectors"]).ok_or_else(bad)?,
        });
    }
    let mut files = Vec::new();
    for file in request["files"].as_array().ok_or_else(bad)? {
        let group = file["group"].as_u64().ok_or_else(bad)? as usize;
        if group >= groups.len() {
            return Err(bad());
        }
        let added = match &file["added"] {
            Value::Null => None,
            lines => Some(serde_json::from_value(lines.clone()).map_err(|_| bad())?),
        };
        files.push(File {
            path: file["path"].as_str().ok_or_else(bad)?.into(),
            digest: file["digest"].as_str().ok_or_else(bad)?.into(),
            group,
            added,
        });
    }
    let work = Work {
        top,
        groups,
        files,
        #[cfg(test)]
        hold: request["hold"]["point"]
            .as_str()
            .zip(request["hold"]["path"].as_str())
            .map(|(point, path)| (point.into(), path.into())),
    };
    Ok((work, deadline, reserve))
}

struct WorkerSink<W: Write> {
    out: W,
    reserve: Instant,
}

impl<W: Write> WorkerSink<W> {
    fn send(&mut self, value: Value) {
        // A parent that stopped reading kills this process; nothing else needs the line.
        let _ = writeln!(self.out, "{value}").and_then(|()| self.out.flush());
    }
}

impl<W: Write> Sink for WorkerSink<W> {
    fn file(&mut self, path: &str) {
        self.send(json!({"file": path}));
    }
    fn reserve_spent(&self) -> bool {
        adlc_base::clock::now() >= self.reserve
    }
    fn clean(&mut self, file: &File) -> Result<(), PackError> {
        self.send(json!({"clean": file.path}));
        Ok(())
    }
}

/// Run the worker: read one request on stdin and stream the results on stdout.
/// The working directory is the repository top. Returns the process exit code.
pub fn lint_worker_main() -> i32 {
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return 1;
    }
    let started = adlc_base::clock::now();
    let mut sink = WorkerSink {
        out: std::io::stdout().lock(),
        reserve: started,
    };
    sink.send(json!({"started": std::process::id()}));
    let result = std::env::current_dir()
        .map_err(|e| worker_error(format!("The lint worker cannot read its folder: {e}.")))
        .and_then(|top| parse(&input, top))
        .and_then(|(work, deadline, reserve)| {
            sink.reserve = started + reserve;
            lint_files(&work, started + deadline, started + reserve, &mut sink)
        });
    let end = match result {
        Ok(End::Done) => json!({"done": true}),
        Ok(End::Cut) => json!({"cut": true}),
        Err(error) => {
            json!({"error": {"message": error.message, "next": error.next, "cause": error.cause}})
        }
    };
    sink.send(end);
    0
}

/// Kills the worker's process group and reaps it on every exit path. The group
/// record goes away after the reap, when the fields drop.
struct Running(Child, #[allow(dead_code)] crate::command::GroupRecord);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = crate::command::kill(&mut self.0);
        // The worker itself, in case the group kill did not reach it.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The parent's side of one call: the clean records it keeps and the time it allows.
pub(crate) trait Parent {
    fn file(&mut self, path: &str);
    /// The instant at which the worker must be killed, given the progress so far.
    fn kill_at(&self) -> Instant;
    fn clean(&mut self, file: &File) -> Result<(), PackError>;
}

/// Run `work` in a worker. The parent kills it at [`Parent::kill_at`] and records each clean
/// file itself, so a kill leaves only whole records.
pub(crate) fn run(
    command: WorkerCommand,
    work: &Work,
    deadline: Instant,
    reserve: Instant,
    parent: &mut dyn Parent,
) -> Result<End, PackError> {
    let now = adlc_base::clock::now();
    let input = request(
        work,
        deadline.saturating_duration_since(now),
        reserve.saturating_duration_since(now),
    )
    .to_string();
    let mut command =
        command().map_err(|e| worker_error(format!("Cannot find the lint worker: {e}.")))?;
    command
        .current_dir(&work.top)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // A fresh group, so the kill reaches anything the worker starts.
    let (child, group) = crate::command::spawn_group(&mut command)
        .map_err(|e| worker_error(format!("Cannot start the lint worker: {e}.")))?;
    let mut child = Running(child, group);
    let mut stdin = child.0.stdin.take().expect("piped stdin");
    // A separate writer, so a worker that does not read cannot block the parent.
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let stdout = child.0.stdout.take().expect("piped stdout");
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    let by_path: BTreeMap<&str, &File> = work
        .files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    loop {
        let wait = parent
            .kill_at()
            .saturating_duration_since(adlc_base::clock::now());
        if wait.is_zero() {
            return Ok(End::Cut);
        }
        let slice = adlc_base::clock::poll_slice(wait);
        let line = match lines.recv_timeout(slice) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(worker_error("The lint worker stopped without a result."));
            }
        };
        // A test harness may print its own lines; only JSON objects are worker events.
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(path) = event["file"].as_str() {
            parent.file(path);
        } else if let Some(path) = event["clean"].as_str() {
            let file = by_path
                .get(path)
                .ok_or_else(|| worker_error("The lint worker reported an unknown file."))?;
            parent.clean(file)?;
        } else if event["done"] == true {
            return Ok(End::Done);
        } else if event["cut"] == true {
            return Ok(End::Cut);
        } else if let Some(error) = event.get("error") {
            let mut reported = PackError::new(
                error["message"]
                    .as_str()
                    .unwrap_or("The lint worker failed."),
                error["next"]
                    .as_str()
                    .unwrap_or("Call done again to repeat the lint."),
            );
            reported.cause = error["cause"].as_str().and_then(known_cause);
            return Err(reported);
        } else if let Some(pid) = event["started"].as_u64() {
            #[cfg(test)]
            LAST_WORKER_PID.with(|last| last.set(u32::try_from(pid).ok()));
            let _ = pid;
        }
    }
}
