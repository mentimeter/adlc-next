//! `adlc-next serve`: JSON Lines in, one final reply per request line out.

use crate::engine::{Engine, ReplyBudget};
use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often serve checks that the process that started it still runs.
const PARENT_CHECK: Duration = Duration::from_secs(1);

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

/// Reads requests until the end of `input` and writes each reply, with the
/// request's `id`, to `out`. A line that is not JSON gets a refusal with a
/// null `id`, and serving goes on. Blank lines are skipped.
pub fn serve(engine: &Engine, input: impl BufRead, out: impl Write) -> io::Result<()> {
    serve_watched(engine, input, out, None)
}

/// [`serve`], which also stops after the reply in progress when `watch` finds the parent gone.
pub fn serve_watched(
    engine: &Engine,
    mut input: impl BufRead,
    mut out: impl Write,
    watch: Option<&ParentWatch>,
) -> io::Result<()> {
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
        let busy = watch.map(|watch| watch.busy.lock().unwrap_or_else(|e| e.into_inner()));
        let reply = match serde_json::from_str::<Value>(&text) {
            Ok(request) => {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let mut written = Ok(());
                let mut reply = engine.handle_with_budget(&request, &mut |budget| {
                    if written.is_ok() && request["replyBudget"] == true {
                        let frame = match budget {
                            ReplyBudget::Work(limit) => json!({"id": id, "replyTimeoutMs": limit.as_millis()}),
                            ReplyBudget::Waiting(limit, waits_for) => json!({"id": id, "replyTimeoutMs": limit.as_millis(), "waitsFor": waits_for}),
                            ReplyBudget::Staged(limit, stage) => json!({"id": id, "replyTimeoutMs": limit.as_millis(), "stage": stage}),
                            ReplyBudget::Publication(limit) => json!({"id": id, "replyTimeoutMs": limit.as_millis(), "phase": "publication"}),
                        };
                        written = writeln!(out, "{frame}").and_then(|()| out.flush());
                    }
                });
                written?;
                let asks = ["approvalPrompt", "approvalPage", "confirmPrompt", "confirmPage"]
                    .iter()
                    .any(|field| reply.get(*field).is_some());
                if asks && native_question_reply(engine, &request, &reply) {
                    // A run whose adapter asks through the harness prompt has no plugin on
                    // serve. A reader of this reply may be the agent, so it gets no nonce and
                    // no prompt that needs one (contract §8, "The serve verb").
                    if let Some(object) = reply.as_object_mut() {
                        for field in ["approvalPrompt", "approvalPage", "confirmPrompt", "confirmPage"] {
                            object.remove(field);
                        }
                    }
                } else if asks {
                    let issue = || -> Result<String, Refusal> {
                        let repo = crate::git::discover(engine.cwd())?;
                        let (nonce, hash) = crate::forward::create().map_err(|error| Refusal::new(
                            "forward-io", format!("Cannot protect the prompt: {error}."),
                            "Call adlc_next with action next to retry."))?;
                        if reply.get("confirmPrompt").is_some() || reply.get("confirmPage").is_some() {
                            let session = request["session"].as_str().unwrap_or_default();
                            crate::confirm::issue_forward(&repo, session, &reply, &hash)?;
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
        writeln!(out, "{reply}")?;
        out.flush()?;
        drop(busy);
        if watch.is_some_and(|watch| watch.gone.load(Ordering::SeqCst)) {
            return Ok(());
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::{CheckCtx, Outcome, Step, StepTable};
    use std::sync::mpsc;
    use std::time::Duration;

    /// Sends each written line to the test as it is flushed.
    struct Lines(mpsc::Sender<Value>, Vec<u8>);
    impl Write for Lines {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.1.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            while let Some(end) = self.1.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.1.drain(..=end).collect();
                self.0.send(serde_json::from_slice(&line).unwrap()).unwrap();
            }
            Ok(())
        }
    }

    #[test]
    fn a_done_that_waits_for_the_machine_lock_sends_one_frame_that_says_why() {
        fn runs_a_command(ctx: &CheckCtx) -> Outcome {
            match adlc_packs::command::run(ctx.top, "git --version", &Default::default()) {
                Ok(_) => Outcome::Pass,
                Err(error) => Outcome::NotReady {
                    message: error.message,
                    next: error.next,
                },
            }
        }
        let repo = crate::testutil::temp_repo("serve-machine-lock");
        let locks = repo.join(".git/machine-lock");
        std::fs::create_dir_all(&locks).unwrap();
        let engine = Engine::new(
            repo.to_path_buf(),
            StepTable::new(vec![Step {
                id: "mutation",
                instruction: "Call done.",
                may_write: &[],
                why: "Test hooks",
                check: runs_a_command,
                dispatch: None,
            }])
            .unwrap(),
        )
        .with_machine_lock_dir(locks.clone());
        let holder =
            crate::machine_lock::acquire(&locks, "T-other at build", Duration::ZERO, &mut |_| {
                panic!("the lock was free")
            })
            .unwrap()
            .unwrap();
        let (sender, lines) = mpsc::channel();
        let input = concat!(
            r#"{"id":"start","session":"s-1","op":"start","request":"Synthetic request"}"#,
            "\n",
            r#"{"id":"done","session":"s-1","op":"done","replyBudget":true}"#,
            "\n"
        );
        std::thread::scope(|scope| {
            let served = scope.spawn(|| {
                adlc_models::stub::without_provider_env(|| {
                    serve(&engine, input.as_bytes(), Lines(sender, Vec::new()))
                })
            });
            let started = lines.recv().unwrap();
            assert_eq!(started["ok"], true, "{started}");
            // The start marker: the wait frame is on the wire before the lock is free.
            let frame = lines.recv().unwrap();
            let limit = adlc_packs::steps::STEP_BUDGET
                + Duration::from_secs(60)
                + crate::machine_lock::WAIT_CAP;
            assert_eq!(
                frame,
                json!({
                    "id": "done",
                    "replyTimeoutMs": limit.as_millis() as u64,
                    "waitsFor": "The machine-wide lock for builds, test suites and mutation. Run T-other at build holds it."
                })
            );
            // The release marker: the other run's step ends.
            drop(holder);
            let reply = lines.recv().unwrap();
            assert_eq!(reply["id"], "done");
            assert_eq!(reply["ok"], true, "{reply}");
            served.join().unwrap().unwrap();
        });
        assert!(lines.try_recv().is_err(), "a second frame followed");
    }
}
