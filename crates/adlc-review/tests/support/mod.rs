#![allow(dead_code)] // Shared fixtures are used by several independent test binaries.
use adlc_models::{ModelReply, ModelRequest, Provider, ProviderError, Usage};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

pub const RUN: &str = "T-0000000000000000000000000A";
pub const EARLIER_RULE: &str = "In a later round, `earlier` lists the paths this run changed before the fix, with the diff of its frozen tests. Round 1 reviewed them. Raise findings only on `files`, and do not report as missing a test or code that `earlier` holds.";
static NEXT: AtomicUsize = AtomicUsize::new(0);
pub struct Repo {
    pub top: PathBuf,
    pub dir: PathBuf,
    pub base: String,
}
impl Default for Repo {
    fn default() -> Self {
        let top = std::env::temp_dir().join(format!(
            "adlc-review-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(top.join("src")).unwrap();
        git(&top, &["init", "-q"]);
        git(&top, &["config", "user.name", "Fixture"]);
        git(&top, &["config", "user.email", "fixture@example.test"]);
        // Preserve fixture bytes on every host. Hardened object/status readers
        // ignore global config, so conversions must not depend on host defaults.
        git(&top, &["config", "core.autocrlf", "false"]);
        std::fs::write(top.join("src/a.rs"), "original\n").unwrap();
        std::fs::write(top.join("REVIEW.md"), "Base rules only.\n").unwrap();
        let changes = top.join(format!(".adlc/changes/{RUN}"));
        std::fs::create_dir_all(&changes).unwrap();
        std::fs::write(changes.join("spec.md"), "Base spec\n").unwrap();
        std::fs::write(changes.join("ticket.json"), "{}\n").unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"}}"#,
        )
        .unwrap();
        git(&top, &["add", "."]);
        git(
            &top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Fixture base",
            ],
        );
        let base = git(&top, &["rev-parse", "HEAD"]);
        let dir = top.join(".git/review-fixture");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("base"), &base).unwrap();
        Self { top, dir, base }
    }
}
impl Repo {
    pub fn write(&self, path: &str, text: &str) {
        let path = self.top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}
pub fn git(top: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
#[derive(Default)]
pub struct StandIn {
    pub requests: Mutex<Vec<ModelRequest>>,
    pub finding: bool,
    pub fail_tests: bool,
    pub panic_tests: bool,
}
impl Provider for StandIn {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        self.requests.lock().unwrap().push(request.clone());
        if request.system.contains("reviewer.tests") {
            assert!(!self.panic_tests, "synthetic provider panic");
            if self.fail_tests {
                return Err(ProviderError::NoKey);
            }
        }
        let answer = if self.finding && request.system.contains("reviewer.correctness") {
            json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]})
        } else {
            json!({"findings":[]})
        };
        Ok(ModelReply {
            answer,
            usage: Usage {
                tokens_in: 1,
                tokens_out: 1,
                cost_usd: Some(0.0),
            },
            model: request.model.as_str().into(),
            id: None,
        })
    }
}
pub fn confirm(repo: &Repo, verdict: &str) {
    let state: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("review.json")).unwrap()).unwrap();
    let findings = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["findings"].as_array().unwrap())
        .map(|f| json!({"id":f["id"],"verdict":verdict,"reason":"Checked the synthetic behavior."}))
        .collect::<Vec<_>>();
    std::fs::write(
        repo.top
            .join(format!(".adlc/changes/{RUN}/review-verdicts.json")),
        json!({"verdicts":findings}).to_string(),
    )
    .unwrap();
}

pub struct FixedReply(pub Value);
impl Provider for FixedReply {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        Ok(ModelReply {
            answer: self.0.clone(),
            usage: Usage {
                tokens_in: 1,
                tokens_out: 1,
                cost_usd: Some(0.0),
            },
            model: request.model.as_str().into(),
            id: None,
        })
    }
}
