//! `adlc-next serve`: JSON Lines in, one final reply per request line out.

use crate::engine::{Engine, ReplyBudget};
use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::SystemTime;

/// How often serve checks that the process that started it still runs.
#[cfg(unix)]
const PARENT_CHECK: std::time::Duration = std::time::Duration::from_secs(1);

/// The process that started serve, watched from a thread. When that process ends, serve
/// stops even if another process keeps its input open (contract §8, "The serve verb").
pub struct ParentWatch {
    /// Held while serve handles a request, so a request in progress finishes first.
    busy: Mutex<()>,
    /// Set when the parent is gone.
    gone: AtomicBool,
}

impl ParentWatch {
    /// Starts the watch thread. Returns `None` when there is no parent to watch: on a
    /// platform without parent ids, or when the parent already ended before the start.
    pub fn start() -> Option<&'static ParentWatch> {
        #[cfg(unix)]
        {
            static WATCH: std::sync::OnceLock<ParentWatch> = std::sync::OnceLock::new();
            let parent = std::os::unix::process::parent_id();
            // Parent id 1 is init: the parent ended already, or serve was never a child.
            if parent == 1 {
                return None;
            }
            let watch = WATCH.get_or_init(|| ParentWatch {
                busy: Mutex::new(()),
                gone: AtomicBool::new(false),
            });
            std::thread::Builder::new()
                .name("serve-parent-watch".into())
                .spawn(move || {
                    // An ended parent hands its children to another process, so the id changes.
                    while std::os::unix::process::parent_id() == parent {
                        std::thread::sleep(PARENT_CHECK);
                    }
                    watch.gone.store(true, Ordering::SeqCst);
                    let _idle = watch.busy.lock().unwrap_or_else(|e| e.into_inner());
                    std::process::exit(0);
                })
                .ok()?;
            Some(watch)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// The executable file that started serve, as it was at the start. An install renames a new
/// file onto the same path, so the file there changes identity (contract §8, "The serve verb").
pub struct ExeIdentity {
    // None means Linux reported that the executable was already unlinked.
    path: Option<PathBuf>,
    file: FileId,
}

/// The facts of a file that an atomic replacement changes.
#[derive(PartialEq, Eq)]
struct FileId {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    len: u64,
    modified: Option<SystemTime>,
}

impl FileId {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            #[cfg(unix)]
            device: meta.dev(),
            #[cfg(unix)]
            inode: meta.ino(),
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

impl ExeIdentity {
    /// The running executable now. `None` when its identity cannot be read: serve then
    /// cannot report a replaced core.
    pub fn record() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            // procfs follows the executable held by the kernel, even after an atomic rename.
            let file = FileId::of(Path::new("/proc/self/exe"))?;
            let path = std::env::current_exe().ok()?;
            let path = (!path.as_os_str().as_bytes().ends_with(b" (deleted)")).then_some(path);
            Some(Self { path, file })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let path = crate::update::running_exe().ok()?;
            let file = FileId::of(&path)?;
            Some(Self {
                path: Some(path),
                file,
            })
        }
    }

    /// Whether the path now holds another file, or no file. One metadata call.
    fn replaced(&self) -> bool {
        self.path
            .as_ref()
            .and_then(|path| FileId::of(path))
            .as_ref()
            != Some(&self.file)
    }
}

/// The working folder of serve, as it was at the start. A folder that was removed and made
/// again at the same path is another folder: serve then has no working folder left
/// (contract §8, "The serve verb").
struct FolderIdentity {
    #[cfg(unix)]
    path: PathBuf,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl FolderIdentity {
    /// The folder at `path` now. `None` off Unix, or when the folder cannot be read: serve then
    /// makes no folder check.
    fn record(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata(path).ok()?;
            Some(Self {
                path: path.to_path_buf(),
                device: meta.dev(),
                inode: meta.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }

    /// Whether the path now holds another folder, or none. One metadata call.
    fn replaced(&self) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&self.path).map_or(true, |meta| {
                (meta.dev(), meta.ino()) != (self.device, self.inode)
            })
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

/// Why serve stopped without handling a request.
#[derive(Clone, Copy)]
enum Replaced {
    Executable,
    Folder,
}

/// The reply to a request that a replaced core does not handle.
fn replaced_reply(id: Value, why: Replaced) -> Value {
    let message = match why {
        Replaced::Executable => {
            "A new adlc-next was installed after this adlc-next serve started, so this old serve did not handle the request and stopped."
        }
        Replaced::Folder => {
            "The working folder of this adlc-next serve was removed or made again after serve started, so serve did not handle the request and stopped."
        }
    };
    with_id(
        Refusal::new(
            "core-replaced",
            message,
            "Start adlc-next serve again and repeat the request. Nothing of it was done.",
        )
        .to_json(),
        id,
    )
}

/// Reads requests until the end of `input` and writes each reply, with the
/// request's `id`, to `out`. A line that is not JSON gets a refusal with a
/// null `id`, and serving goes on. Blank lines are skipped.
pub fn serve(engine: &Engine, input: impl BufRead, out: impl Write + Send) -> io::Result<()> {
    serve_watched(engine, input, out, None, None)
}

/// [`serve`], which also stops after the reply in progress when `watch` finds the parent gone.
/// When the file at `exe` changed, or the working folder was removed or made again, serve refuses
/// the next request with `core-replaced`, unhandled, and stops.
pub fn serve_watched(
    engine: &Engine,
    mut input: impl BufRead,
    out: impl Write + Send,
    watch: Option<&ParentWatch>,
    exe: Option<&ExeIdentity>,
) -> io::Result<()> {
    let out = Mutex::new(out);
    let folder = FolderIdentity::record(engine.cwd());
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        if text.trim().is_empty() {
            continue;
        }
        let replaced = if exe.is_some_and(ExeIdentity::replaced) {
            Some(Replaced::Executable)
        } else if folder.as_ref().is_some_and(FolderIdentity::replaced) {
            Some(Replaced::Folder)
        } else {
            None
        };
        if let Some(why) = replaced {
            let id = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|request| request.get("id").cloned())
                .unwrap_or(Value::Null);
            emit(&out, &replaced_reply(id, why).to_string())?;
            return Ok(());
        }
        let busy = watch.map(|watch| watch.busy.lock().unwrap_or_else(|e| e.into_inner()));
        let parsed = serde_json::from_str::<Value>(&text);
        // A run that this build cannot read, and whose build is kept, goes on with that build.
        // The check reads only; this serve then writes nothing for the request.
        if let Ok(request) = &parsed
            && let Some(forward) = engine.kept_build_for(request)
        {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let mut gave_reply = false;
            let result = forward.serve(&text, |line| {
                // The reply is the line that is no budget frame. It says which build answered.
                let mut value = serde_json::from_str::<Value>(line).unwrap_or(Value::Null);
                if value.is_object() && value.get("replyTimeoutMs").is_none() {
                    value["keptBuild"] = forward.reply_field();
                    gave_reply = true;
                    emit(&out, &value.to_string())
                } else {
                    emit(&out, line)
                }
            });
            match result {
                Ok(()) => {
                    drop(busy);
                    if watch.is_some_and(|watch| watch.gone.load(Ordering::SeqCst)) {
                        return Ok(());
                    }
                    continue;
                }
                Err(crate::kept_forward::Failed::NoReply(why)) => {
                    if !gave_reply {
                        emit(
                            &out,
                            &with_id(forward.no_reply_refusal(&why), id).to_string(),
                        )?;
                    }
                    drop(busy);
                    if watch.is_some_and(|watch| watch.gone.load(Ordering::SeqCst)) {
                        return Ok(());
                    }
                    continue;
                }
                // The copy did not start: nothing was done, so this build answers as without a copy.
                Err(crate::kept_forward::Failed::NotStarted(_)) => {}
            }
        }
        let reply = match parsed {
            Ok(request) => {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let progress = Progress::default();
                let mut written = Ok(());
                // No work, progress or second publication frame may follow a publication frame.
                // A done can recurse into the next step after it publishes, and that step announces
                // its own progress frame.
                let mut published = false;
                let mut announce = |budget: ReplyBudget| {
                    if written.is_err() || request["replyBudget"] != true || published {
                        return;
                    }
                    let (frame, publication) = match budget {
                        ReplyBudget::Work(limit) => (
                            json!({"id": id, "replyTimeoutMs": limit.as_millis()}),
                            false,
                        ),
                        ReplyBudget::Staged(limit, stage) => (
                            json!({"id": id, "replyTimeoutMs": limit.as_millis(), "stage": stage}),
                            false,
                        ),
                        ReplyBudget::Publication(limit) => (
                            json!({"id": id, "replyTimeoutMs": limit.as_millis(), "phase": "publication"}),
                            true,
                        ),
                        ReplyBudget::Progress(limit) => {
                            let ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
                            let line = json!({"id": id, "replyTimeoutMs": ms, "progress": true});
                            let mut writer = out.lock().unwrap_or_else(|e| e.into_inner());
                            progress.activate(ms);
                            written = write_line(&mut *writer, &line.to_string());
                            return;
                        }
                    };
                    if publication {
                        // No progress frame may follow a publication frame.
                        published = true;
                        let mut writer = out.lock().unwrap_or_else(|e| e.into_inner());
                        progress.stop();
                        written = write_line(&mut *writer, &frame.to_string());
                        return;
                    }
                    written = emit(&out, &frame.to_string());
                };
                let live_progress = request["op"] == "done"
                    && request["replyBudget"] == true
                    && request["replyProgress"] == true;
                let mut reply = if live_progress {
                    std::thread::scope(|scope| {
                        let ticker = scope.spawn(|| progress_frames(&out, &id, &progress));
                        let _stop = StopProgress(&progress);
                        let reply = engine.handle_with_budget(&request, &mut announce);
                        progress.stop();
                        drop(_stop);
                        let _ = ticker.join();
                        reply
                    })
                } else {
                    engine.handle_with_budget(&request, &mut announce)
                };
                written?;
                let leader_form = reply.get("leaderWait").is_some()
                    && reply.get("questionPrompt").is_some();
                let asks = leader_form
                    || ["approvalPrompt", "openSpec", "confirmPrompt", "confirmPage"]
                        .iter()
                        .any(|field| reply.get(*field).is_some());
                if asks && native_question_reply(engine, &request, &reply) {
                    // A run whose adapter asks through the harness prompt has no plugin on
                    // serve. A reader of this reply may be the agent, so it gets no nonce and
                    // no prompt that needs one (contract §8, "The serve verb").
                    if let Some(object) = reply.as_object_mut() {
                        for field in [
                            "approvalPrompt",
                            "openSpec",
                            "confirmPrompt",
                            "confirmPage",
                            "questionPrompt",
                        ] {
                            object.remove(field);
                        }
                    }
                } else if asks {
                    let issue = || -> Result<String, Refusal> {
                        let repo = crate::git::discover(engine.cwd())?;
                        let (nonce, hash) = crate::forward::create().map_err(|error| Refusal::new(
                            "forward-io", format!("Cannot protect the prompt: {error}."),
                            "Call adlc_next with action next to retry."))?;
                        let session = request["session"].as_str().unwrap_or_default();
                        if reply.get("confirmPrompt").is_some() || reply.get("confirmPage").is_some() {
                            crate::confirm::issue_forward(&repo, session, &reply, &hash)?;
                        } else if leader_form && reply.get("approvalPrompt").is_none() {
                            crate::forward::issue_leader_form(&repo, &reply, session, &hash)?;
                        } else {
                            crate::forward::issue_approval(&repo, &reply, &hash)?;
                        }
                        Ok(nonce)
                    };
                    match issue() {
                        Ok(nonce) => reply["forward"] = json!(nonce),
                        Err(error) => reply = error.to_json(),
                    }
                }
                // Bind the original prompt before a session with no UI relays its ask.
                crate::engine::owner_ask::relay_for_request(&mut reply, &request);
                with_id(reply, id)
            }
            Err(e) => with_id(
                Refusal::new(
                    "bad-json",
                    format!("The line is not valid JSON: {e}."),
                    "Send one JSON object per line, like {\"id\": \"1\", \"session\": \"s\", \"op\": \"next\"}.",
                )
                .to_json(),
                Value::Null,
            ),
        };
        // Compact JSON has no raw newline, so a reply is always one line.
        emit(&out, &reply.to_string())?;
        drop(busy);
        if watch.is_some_and(|watch| watch.gone.load(Ordering::SeqCst)) {
            return Ok(());
        }
    }
}

fn write_line<W: Write>(writer: &mut W, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn emit<W: Write>(out: &Mutex<W>, line: &str) -> io::Result<()> {
    let mut writer = out.lock().unwrap_or_else(|e| e.into_inner());
    write_line(&mut *writer, line)
}

/// The keep-alive state of one `done` request that may send progress frames.
#[derive(Default)]
struct Progress {
    state: Mutex<ProgressState>,
    changed: Condvar,
}

#[derive(Default)]
struct ProgressState {
    limit: Option<u64>,
    stopped: bool,
}

impl Progress {
    fn activate(&self, ms: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.limit = Some(ms);
        self.changed.notify_all();
    }

    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopped = true;
        self.changed.notify_all();
    }
}

struct StopProgress<'a>(&'a Progress);

impl Drop for StopProgress<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Writes a progress frame every [`crate::engine::DONE_PROGRESS_INTERVAL`] while a `done`
/// check runs, until the request stops or a publication frame ends the work.
fn progress_frames<W: Write>(out: &Mutex<W>, id: &Value, progress: &Progress) {
    let mut state = progress.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if state.stopped {
            return;
        }
        let Some(limit) = state.limit else {
            state = progress
                .changed
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
            continue;
        };
        let (next, outcome) = progress
            .changed
            .wait_timeout(state, crate::engine::DONE_PROGRESS_INTERVAL)
            .unwrap_or_else(|e| e.into_inner());
        state = next;
        if state.stopped {
            return;
        }
        if !outcome.timed_out() || state.limit != Some(limit) {
            continue;
        }
        drop(state);
        match write_progress(out, id, progress, limit) {
            Ok(true) => {}
            Ok(false) | Err(_) => return,
        }
        state = progress.state.lock().unwrap_or_else(|e| e.into_inner());
    }
}

fn write_progress<W: Write>(
    out: &Mutex<W>,
    id: &Value,
    progress: &Progress,
    limit: u64,
) -> io::Result<bool> {
    let mut writer = out.lock().unwrap_or_else(|e| e.into_inner());
    let current = {
        let state = progress.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return Ok(false);
        }
        state.limit.unwrap_or(limit)
    };
    let line = json!({"id": id, "replyTimeoutMs": current, "progress": true});
    write_line(&mut *writer, &line.to_string())?;
    Ok(true)
}

/// Whether `reply` belongs to a run whose adapter reports `nativeQuestion`, or to a run whose
/// state cannot be read. The run is the one the reply names, or else the one that the
/// session's pending confirmation names. A reply with neither belongs to no run.
fn native_question_reply(engine: &Engine, request: &Value, reply: &Value) -> bool {
    let Ok(repo) = crate::git::discover(engine.cwd()) else {
        return true;
    };
    let run = match reply.get("run").and_then(Value::as_str) {
        Some(run) => run.to_owned(),
        None if reply.get("confirmPrompt").is_some() || reply.get("confirmPage").is_some() => {
            let session = request["session"].as_str().unwrap_or_default();
            match crate::confirm::pending_run_of(&repo, session) {
                Ok(Some(run)) => run,
                Ok(None) => return false,
                Err(_) => return true,
            }
        }
        None => return false,
    };
    !crate::state::load(&repo.common_dir, &run)
        .is_ok_and(|st| !crate::engine::no_approve_action(&st))
}

fn with_id(mut reply: Value, id: Value) -> Value {
    reply["id"] = id;
    reply
}
