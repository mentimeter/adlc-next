//! Scripted existing-work runs through the public serve protocol.
#![allow(dead_code)]
use crate::{
    fixture::{Repo, git},
    support,
};
use adlc_evidence::Statement;
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::path::PathBuf;

#[path = "pull_server.rs"]
mod pull_server;

pub const TEST: &str = "#[test]\nfn expected() { assert_eq!(synthetic_answer::answer(), 42); }\n";
pub struct Run {
    pub repo: Repo,
    pub base: String,
    pub id: String,
    pub models: Stub,
    pub tail: bool,
    host: pull_server::Server,
}
impl Run {
    pub fn open(behavior: bool, base_red: bool, hollow: bool, scoped: bool) -> Self {
        let repo = Repo::new();
        support::signing::signal_repo(&repo.0);
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        std::fs::create_dir_all(repo.0.join("src")).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        repo.commit("Cargo.toml", "[package]\nname = \"synthetic-answer\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n");
        repo.commit(
            "Cargo.lock",
            "version = 4\n[[package]]\nname = \"synthetic-answer\"\nversion = \"0.1.0\"\n",
        );
        repo.commit(".gitignore", "/target/\n");
        repo.commit("src/lib.rs", "pub fn answer() -> u32 { 0 }\n");
        if base_red {
            repo.commit(
                "tests/base.rs",
                "#[test]\nfn broken() { panic!(\"base is red\"); }\n",
            );
        }
        let test = if scoped {
            json!({"command":"cargo test --offline --invalid-flag","scopes":[{"paths":["src/**","tests/**"],"command":"cargo test --offline"}]})
        } else {
            json!({"command":"cargo test --offline"})
        };
        let base = repo.commit(
            ".adlc/config.json",
            &json!({
                "signing":{"mode":"git","emailDomain":"example.org"}, "test":test,
                "staticChecks":{"rust/format":"git --version","rust/clippy":"git --version"}
            })
            .to_string(),
        );
        repo.bare();
        git(&repo.0, &["push", "origin", "main"]);
        git(
            &repo.0,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&repo.0, &["checkout", "-q", "-b", "change"]);
        if behavior {
            repo.commit("src/lib.rs", "pub fn answer() -> u32 { 42 }\n");
            repo.commit(
                "tests/expected.rs",
                if hollow {
                    "#[test]\nfn expected() { assert!(true); }\n"
                } else {
                    TEST
                },
            );
        } else {
            repo.commit("guide.md", "# Synthetic existing guide\n");
        }
        // The commit messages provide intent without a network owner lookup.
        git(
            &repo.0,
            &[
                "commit",
                "--allow-empty",
                "-m",
                "Document verified answer behavior for callers",
            ],
        );
        let mut responses = vec![Response::json(
            200,
            json!({
                "model":"synthetic/judge", "usage":{"prompt_tokens":1,"completion_tokens":1},
                "choices":[{"message":{"content":json!({"verdicts":[
                    {"signal":"behavior-change","verdict":if behavior {"add"} else {"none"},"reason":"synthetic diff"}
                ]}).to_string()}}]
            }),
        )];
        responses.extend((0..8).map(|_| {
            Response::json(
                200,
                json!({
                    "model":"synthetic/reviewer", "usage":{"prompt_tokens":1,"completion_tokens":1},
                    "choices":[{"message":{"content":"{\"findings\":[]}"}}]
                }),
            )
        }));
        let models = Stub::start(responses);
        let host = pull_server::Server::new();
        let mut run = Self {
            repo,
            base,
            id: String::new(),
            models,
            host,
            tail: false,
        };
        let reply = run.call(&["start"]);
        assert_eq!(reply["step"], "plan", "{reply}");
        run.id = reply["run"].as_str().unwrap().into();
        let reply = run.call(&["done"]);
        assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
        support::planning::write_plan(&run.repo.0, &run.id);
        let folder = run.repo.0.join(format!(".adlc/changes/{}", run.id));
        let path = folder.join("ticket.json");
        let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        ticket["request"] =
            json!({"text":run.state()["request"],"source":{"kind":"existing-work","ref":null}});
        if !behavior {
            ticket["signals"] = json!([]);
            ticket["tests"] = json!({"required":false,"skipReason":"Documentation only"});
        }
        std::fs::write(path, ticket.to_string()).unwrap();
        std::fs::write(
            folder.join("spec.md"),
            support::planning::SPEC.replace("cargo test", "git version"),
        )
        .unwrap();
        run.commit_all();
        assert_eq!(run.call(&["done"])["step"], "questions");
        assert_eq!(run.call(&["done"])["step"], "plan-approval");
        support::signing::approve_signal_plan(&run.repo.0, &run.id);
        let reply = run.call(&["done"]);
        assert_eq!(reply["step"], "base-proof", "{reply}");
        run
    }
    pub fn call(&self, args: &[&str]) -> Value {
        let settings = self.repo.0.join(".git/existing-settings.json");
        std::fs::write(
            &settings,
            json!({"pullRequest":{"hold":!self.tail}}).to_string(),
        )
        .unwrap();
        let mut serve = adlc_conformance::core::Serve::start_with_env(
            std::path::Path::new(support::BIN),
            &self.repo.0,
            &[
                ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
                ("ADLC_NEXT_STEP_TABLE", "builtin"),
                (adlc_models::GatewayProvider::BASE_ENV, &self.models.url()),
                (adlc_models::ApiKey::ENV, "synthetic-model-value"),
                ("GH_TOKEN", "synthetic-host-value"),
                ("GITHUB_API_URL", &self.host.url),
            ],
        )
        .unwrap();
        let reply = serve
            .ask(
                &json!({"op":args[0],"session":"existing-steps","id":"1"}).to_string(),
                std::time::Duration::from_secs(30),
            )
            .unwrap();
        if args == ["done"] && support::planning::commit_after_refusal(&self.repo.0, &reply) {
            return self.call(args);
        }
        reply
    }
    pub fn dir(&self) -> PathBuf {
        self.repo.0.join(".git/adlc-next/runs").join(&self.id)
    }
    pub fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir().join("state.json")).unwrap()).unwrap()
    }
    pub fn ticket(&self) -> Value {
        serde_json::from_slice(
            &std::fs::read(
                self.repo
                    .0
                    .join(format!(".adlc/changes/{}/ticket.json", self.id)),
            )
            .unwrap(),
        )
        .unwrap()
    }
    pub fn commit_all(&self) {
        git(&self.repo.0, &["add", "."]);
        git(
            &self.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic plan and checks",
            ],
        );
    }
    pub fn chain(&self) -> Vec<Statement> {
        adlc_evidence::read_chain(&self.repo.0, &self.id)
            .unwrap()
            .into_iter()
            .map(|(_, bytes)| serde_json::from_slice(&bytes).unwrap())
            .collect()
    }
    pub fn evidence(&self, step: &str, name: &str) -> Value {
        let chain = self.chain();
        let entry = chain
            .iter()
            .find(|st| st.predicate.step == step)
            .unwrap()
            .predicate
            .evidence
            .iter()
            .find(|e| e.name == name)
            .unwrap();
        let digest = entry.digest.strip_prefix("sha256:").unwrap();
        serde_json::from_str(&git(
            &self.repo.0,
            &[
                "show",
                &format!(
                    "refs/adlc/evidence/{}/{}:sha256/{digest}",
                    adlc_evidence::shard(&self.id),
                    self.id
                ),
            ],
        ))
        .unwrap()
    }
    pub fn prove(&self) -> Value {
        let reply = self.call(&["done"]);
        assert_eq!(reply["step"], "build", "{reply}");
        reply
    }
    pub fn finish(&self, behavior: bool) {
        self.prove();
        assert_eq!(self.call(&["done"])["step"], "static-checks");
        let mut reply = self.call(&["done"]);
        if behavior {
            assert_eq!(reply["step"], "mutation", "{reply}");
            reply = self.call(&["done"]);
        }
        assert_eq!(reply["step"], "review", "{reply}");
        let reply = self.call(&["done"]);
        assert_eq!(reply["ok"], true, "{reply}");
        if self.tail {
            assert_eq!(reply["step"], "pull-request", "{reply}");
        } else {
            assert!(reply["step"].is_null(), "{reply}");
        }
        assert_eq!(self.chain().last().unwrap().predicate.step, "certificate");
    }
    pub fn pull_request(&self) {
        let head = git(&self.repo.0, &["rev-parse", "HEAD"]);
        git(
            &self.repo.0,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                self.repo.0.join(".git/remote.git").to_str().unwrap(),
            ],
        );
        git(
            &self.repo.0,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/example/project.git",
            ],
        );
        self.host.open(&head);
        // The closing certificate has already pinned the head checked here.
        let reply = self.call(&["next"]);
        assert_eq!(reply["step"], "pull-request", "{reply}");
        let reply = self.call(&["done"]);
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["step"].is_null(), "{reply}");
    }
}
