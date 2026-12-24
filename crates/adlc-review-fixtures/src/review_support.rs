#![allow(dead_code)] // Shared fixtures are used by several independent test binaries.
use adlc_conformance::fixture::Scratch;
use adlc_models::{ModelReply, ModelRequest, Provider, ProviderError, Usage};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex};

pub const RUN: &str = "T-0000000000000000000000000A";
/// The production check of a run with `rules` and the built-in pack test files.
pub fn production_with(rules: &adlc_signals::RepoRules, path: &str) -> bool {
    let packs = adlc_packs::manifest::builtin().unwrap();
    adlc_signals::production_path(path, rules, &|p| packs.iter().any(|pack| pack.is_test(p)))
}
/// [`production_with`] with the default repository rules.
pub fn production(path: &str) -> bool {
    production_with(&adlc_signals::RepoRules::default(), path)
}
pub struct Repo {
    pub top: PathBuf,
    pub dir: PathBuf,
    pub base: String,
    _scratch: Scratch,
}
impl Default for Repo {
    fn default() -> Self {
        let scratch = Scratch::temp("adlc-review");
        let top = scratch.path.clone();
        std::fs::create_dir_all(top.join("src")).unwrap();
        git(&top, &["init", "-q", "--initial-branch=master"]);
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
        Self {
            top,
            dir,
            base,
            _scratch: scratch,
        }
    }
}
impl Repo {
    pub fn write(&self, path: &str, text: &str) {
        let path = self.top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}
pub fn git(top: &std::path::Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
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
    /// The provider's check does not uphold the verifier's dismissals.
    pub overturn_dismissals: bool,
    /// The findings of each fix review, in order. Empty after the list ends.
    pub fix_replies: Mutex<Vec<Value>>,
}
/// The provider's answer to a check of the verifier's dismissals, or `None` for any other
/// request. It gives one check for each finding in the request.
pub fn dismissal_checks(request: &ModelRequest, upheld: bool) -> Option<Value> {
    if !request.system.contains("reviewer.dismissal") {
        return None;
    }
    let data: Value = serde_json::from_str(request.packet.split_once('\n')?.1).ok()?;
    let checks: Vec<Value> = data["findings"]
        .as_array()?
        .iter()
        .map(|f| json!({"id":f["id"],"upheld":upheld,"reason":"Synthetic check of the dismissal."}))
        .collect();
    Some(json!({"checks":checks}))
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
        let answer = if let Some(checks) = dismissal_checks(request, !self.overturn_dismissals) {
            checks
        } else if request.system.contains("reviewer.fix") {
            let mut replies = self.fix_replies.lock().unwrap();
            let findings = if replies.is_empty() {
                json!([])
            } else {
                replies.remove(0)
            };
            json!({"findings": findings})
        } else if self.finding
            && (request.system.contains("reviewer.correctness")
                || request.system.contains("reviewer.sample.layers"))
        {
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
/// Write a finished reviewer answer for `id` in `round`.
pub fn answer_findings(repo: &Repo, round: u8, id: &str, value: Value) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-r{round}-{id}.json"),
        &finished(value).to_string(),
    );
}
/// Write the answer of fix review `pass` of `round`: a finished findings reply.
pub fn answer_fix(repo: &Repo, round: u8, pass: u8, findings: Value) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-r{round}-review-fix{pass}.json"),
        &json!({"findings": findings, "complete": true}).to_string(),
    );
}
pub fn confirm(repo: &Repo, verdict: &str) {
    let state: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join("review.json")).unwrap()).unwrap();
    let findings = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["findings"].as_array().unwrap())
        .map(|f| {
            let mut entry = json!({"id":f["id"],"verdict":verdict,"reason":"Checked the synthetic behavior.","checked":{"paths":[f["path"]],"commands":[{"command":"cargo test","exit":0}]}});
            if f.get("tag").is_some_and(|tag| !tag.is_null()) {
                entry["tagVerdict"] = json!({"verdict":"confirmed","reason":"Confirmed the synthetic tag."});
            }
            entry
        })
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
            answer: dismissal_checks(request, true).unwrap_or_else(|| self.0.clone()),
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

/// A fixed reviewer and verifier reply whose dismissal check answers `upheld`.
pub struct FixedReplyCheck {
    pub reply: Value,
    pub upheld: bool,
}
impl Provider for FixedReplyCheck {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        Ok(ModelReply {
            answer: dismissal_checks(request, self.upheld).unwrap_or_else(|| self.reply.clone()),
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

/// A harness reviewer answer that states its review finished (contract §6, "Review: proof of
/// reviewer answers and verdicts"). A value that already has `complete` stays as given.
pub fn finished(mut answer: Value) -> Value {
    if let Some(object) = answer.as_object_mut() {
        object.entry("complete").or_insert(Value::Bool(true));
    }
    answer
}

/// Write the `reviewer.dismissal` subagent's answer for the open dismissal check of `kind`
/// (`review` or `second-opinion`): one check for each saved dismissal, with `upheld`.
pub fn check_dismissals(repo: &Repo, kind: &str, upheld: bool) {
    let state: Value =
        serde_json::from_slice(&std::fs::read(repo.dir.join(format!("{kind}.json"))).unwrap())
            .unwrap();
    assert_eq!(state["phase"], "dismissing", "{state}");
    let checks: Vec<Value> = state["pending_decisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["verdict"] == "dismissed")
        .map(|d| json!({"id":d["id"],"upheld":upheld,"reason":"Synthetic check of the dismissal."}))
        .collect();
    repo.write(
        &format!(
            ".adlc/changes/{RUN}/review-r{}-dismissal.json",
            state["round"]
        ),
        &json!({ "checks": checks }).to_string(),
    );
}
