//! The engine: one request in, one reply out. It owns the four verbs, `status`
//! and `why`, and the flail counter.

use crate::steps::StepTable;
use serde_json::Value;
use std::path::PathBuf;

/// How many refused `done` calls on one step before the run hands over to the owner.
pub const FLAIL_LIMIT: u32 = 3;

pub struct Engine {
    cwd: PathBuf,
    table: StepTable,
}

impl Engine {
    pub fn new(cwd: PathBuf, table: StepTable) -> Self {
        Self { cwd, table }
    }

    /// Answers one request. The reply has no `id`; the caller adds it.
    pub fn handle(&self, _req: &Value) -> Value {
        let _ = (&self.cwd, &self.table);
        unimplemented!("engine")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::builtin;
    use crate::testutil::temp_repo;
    use serde_json::json;
    use std::path::Path;

    fn engine(repo: &Path) -> Engine {
        Engine::new(repo.to_path_buf(), builtin())
    }

    fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
        let mut req = json!({ "session": "s-1", "op": op });
        for (k, v) in extra.as_object().unwrap() {
            req[k] = v.clone();
        }
        engine.handle(&req)
    }

    fn write_note(repo: &Path, run: &str, step: &str) {
        let dir = repo.join(".adlc").join("changes").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{step}.md")), "done\n").unwrap();
    }

    #[test]
    fn done_for_finished_step_returns_open_packet() {
        let repo = temp_repo("engine-finished-step");
        let engine = engine(&repo);
        let started = ask(&engine, "start", json!({ "request": "x" }));
        let run = started["run"].as_str().unwrap().to_string();
        write_note(&repo, &run, "stub-one");
        let advanced = ask(&engine, "done", json!({}));
        assert_eq!(advanced["step"], "stub-two");
        let again = ask(&engine, "done", json!({ "step": "stub-one" }));
        assert_eq!(again["ok"], true, "{again}");
        assert_eq!(again["step"], "stub-two");
        assert_eq!(again["position"], json!([2, 3]));
    }

    #[test]
    fn unknown_question_refused_with_next() {
        let repo = temp_repo("engine-unknown-question");
        let engine = engine(&repo);
        ask(&engine, "start", json!({ "request": "x" }));
        let reply = ask(
            &engine,
            "answer",
            json!({ "question": "nope", "text": "hi" }),
        );
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["refusal"]["code"], "unknown-question");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.contains("next"), "{next}");
    }

    #[test]
    fn answer_retry_clears_handover() {
        let repo = temp_repo("engine-retry");
        let engine = engine(&repo);
        let started = ask(&engine, "start", json!({ "request": "x" }));
        let run = started["run"].as_str().unwrap().to_string();
        for _ in 0..FLAIL_LIMIT {
            ask(&engine, "done", json!({}));
        }
        let status = ask(&engine, "status", json!({}));
        assert_eq!(status["waitingFor"], "owner");
        assert_eq!(status["flail"]["count"], FLAIL_LIMIT);
        let reply = ask(
            &engine,
            "answer",
            json!({ "question": "handover-stub-one", "text": "retry" }),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["waitingFor"], "agent");
        assert!(reply["questions"].is_null());
        assert_eq!(ask(&engine, "status", json!({}))["flail"]["count"], 0);
        write_note(&repo, &run, "stub-one");
        assert_eq!(ask(&engine, "done", json!({}))["step"], "stub-two");
    }
}
