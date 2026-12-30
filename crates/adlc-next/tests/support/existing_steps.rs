//! Scripted retroactive runs through the public serve protocol.
#![allow(dead_code)]
use crate::{
    fixture::{Repo, git},
    support,
};
use adlc_conformance::model_stub::{Response, Stub};
use adlc_evidence::Statement;
use serde_json::{Value, json};
use std::path::PathBuf;

pub(crate) use crate::pull_server;

pub const TEST: &str = "#[test]\nfn expected() { assert_eq!(synthetic_answer::answer(), 42); }\n";
/// A passing test at the base that the commits do not touch.
pub const UNRELATED_TEST: &str = "#[test]\nfn unrelated() { assert!(true); }\n";
enum BaseTest {
    None,
    Red,
    Flaky,
    BrokenLegacy,
    Existing,
    Unrelated,
}
pub struct Run {
    pub repo: Repo,
    pub base: String,
    pub id: String,
    pub models: Stub,
    /// The harness judge subagent: `start` and `done` answer its dispatches from this queue.
    pub judge: std::cell::RefCell<adlc_conformance::core::HarnessJudge>,
    pub tail: bool,
    /// Use the real cargo instead of the stand-in that prints recorded test output.
    pub real_cargo: bool,
    host: pull_server::Server,
}
impl Run {
    pub fn open(behavior: bool, base_red: bool, hollow: bool, scoped: bool) -> Self {
        Self::open_with_request(behavior, base_red, hollow, scoped, None)
    }
    pub fn open_with_request(
        behavior: bool,
        base_red: bool,
        hollow: bool,
        scoped: bool,
        request: Option<&str>,
    ) -> Self {
        let base = if base_red {
            BaseTest::Red
        } else {
            BaseTest::None
        };
        Self::open_options(
            behavior, base, hollow, scoped, request, false, true, false, false, false, false,
            false, false, None, false,
        )
    }
    pub fn open_config_only(approve: bool) -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            None,
            true,
            approve,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            false,
        )
    }
    /// A retroactive behaviour-preserving refactor with no new test, with a person-approved plan.
    pub fn open_refactor(approve: bool) -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            None,
            false,
            approve,
            true,
            false,
            false,
            false,
            false,
            false,
            None,
            true,
        )
    }
    /// A retroactive behavior-preserving plan whose branch updates an existing test.
    pub fn open_refactor_updating_test(approve: bool) -> Self {
        Self::open_options(
            true,
            BaseTest::Existing,
            false,
            false,
            None,
            false,
            approve,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            true,
        )
    }
    /// A retroactive behavior change whose base also holds `tests/unrelated.rs`, a passing test
    /// that the commits do not touch.
    pub fn open_with_unrelated_test() -> Self {
        Self::open_options(
            true,
            BaseTest::Unrelated,
            false,
            false,
            None,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            false,
        )
    }
    /// A retroactive run whose base has one test that fails once and then passes.
    pub fn open_flaky_base() -> Self {
        Self::open_options(
            true,
            BaseTest::Flaky,
            false,
            false,
            None,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            false,
        )
    }
    /// A behavior change with no test in `B..H`, and a plan that names a repair test.
    pub fn open_untested(approve: bool) -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            None,
            false,
            approve,
            true,
            true,
            false,
            false,
            false,
            false,
            None,
            false,
        )
    }
    /// A behavior change with no test in `B..H`, plan files committed without a repair test.
    pub fn open_untested_plan_refused() -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            None,
            false,
            false,
            true,
            false,
            true,
            true,
            false,
            false,
            None,
            false,
        )
    }
    /// A retroactive run with an enforced practice that has a plan record.
    pub fn open_with_practice() -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            None,
            false,
            true,
            false,
            false,
            false,
            false,
            true,
            false,
            None,
            false,
        )
    }
    /// A retroactive run at `plan`, before its first `done`: the enforced practice lists
    /// `require_new` as its `plan.requireNew`, and the plan holds a record for a proof file only.
    pub fn open_with_require_new(require_new: &str) -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            None,
            false,
            true,
            false,
            false,
            true,
            false,
            true,
            false,
            Some(require_new),
            false,
        )
    }
    /// Commits break one existing test that passes on the base, so build sees `passes-on-base`.
    pub fn open_broken_legacy() -> Self {
        Self::open_options(
            true,
            BaseTest::BrokenLegacy,
            false,
            false,
            None,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            false,
        )
    }
    /// Extra work at base-proof, with the commits' own test failing at the recorded head.
    pub fn open_extra_red_head() -> Self {
        Self::open_options(
            true,
            BaseTest::None,
            false,
            false,
            Some("Also return seven from an extra answer"),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            true,
            None,
            false,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn open_options(
        behavior: bool,
        base: BaseTest,
        hollow: bool,
        scoped: bool,
        request: Option<&str>,
        config_only: bool,
        approve: bool,
        untested: bool,
        plan_test: bool,
        stop_before_plan_done: bool,
        auto_approval: bool,
        practice: bool,
        red_head: bool,
        require_new: Option<&str>,
        preserved: bool,
    ) -> Self {
        let repo = Repo::new();
        support::signing::signal_repo(&repo.0);
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        std::fs::create_dir_all(repo.0.join("src")).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        repo.commit("Cargo.toml", "[package]\nname = \"synthetic-answer\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n");
        repo.commit(
            "Cargo.lock",
            "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"synthetic-answer\"\nversion = \"0.1.0\"\n",
        );
        repo.commit(".gitignore", "/target/\n");
        repo.commit("src/lib.rs", "pub fn answer() -> u32 { 0 }\n");
        let broken_legacy = matches!(base, BaseTest::BrokenLegacy);
        let existing = matches!(base, BaseTest::Existing);
        match base {
            BaseTest::None => {}
            BaseTest::Existing => {
                repo.commit(
                    "tests/expected.rs",
                    "#[test]\nfn expected() { assert_eq!(synthetic_answer::answer(), 0); }\n",
                );
            }
            BaseTest::Unrelated => {
                repo.commit("tests/unrelated.rs", UNRELATED_TEST);
            }
            BaseTest::Red => {
                repo.commit(
                    "tests/base.rs",
                    "#[test]\nfn broken() { panic!(\"base is red\"); }\n",
                );
            }
            BaseTest::Flaky => {
                repo.commit(
                    "tests/flaky.rs",
                    "#[test]\nfn flaky_once() {\n    let marker = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"flaky-once\");\n    if !marker.exists() {\n        std::fs::write(&marker, \"\").unwrap();\n        panic!(\"synthetic flaky failure\");\n    }\n}\n",
                );
            }
            BaseTest::BrokenLegacy => {
                repo.commit(
                    "src/lib.rs",
                    "pub fn answer() -> u32 { 0 }\npub fn legacy() -> u32 { 0 }\n",
                );
                repo.commit(
                    "tests/legacy.rs",
                    "#[test]\nfn legacy() { assert_eq!(synthetic_answer::legacy(), 0); }\n",
                );
            }
        }
        let test = if config_only {
            json!({"command":"git --version", "selection":"configured", "scopes":[{"paths":[".prettierignore"],"command":"git --version"}]})
        } else if scoped {
            json!({"command":"cargo test --offline --invalid-flag","selection":"configured","scopes":[{"paths":["src/**","tests/**"],"command":"cargo test --offline"}]})
        } else {
            json!({"command":"cargo test --offline", "selection":"configured"})
        };
        if practice {
            std::fs::create_dir_all(repo.0.join("tools/sample-pack")).unwrap();
            let mut manifest = json!({
                "schema":"adlc.external-pack/2", "id":"sample", "version":"0.1.0",
                "prose":{"planner":"planner.md"},
                "practices":[{
                    "id":"proof", "when":{"paths":["src/**"]},
                    "files":{"paths":["evals/**"]},
                    "plan":{"heading":"Evidence","actions":["create","reuse","update"]}
                }]
            });
            if let Some(list) = require_new {
                manifest["practices"][0]["plan"]["requireNew"] =
                    serde_json::from_str(list).unwrap();
            }
            repo.commit("tools/sample-pack/pack.json", &manifest.to_string());
            repo.commit(
                "tools/sample-pack/planner.md",
                "# Sample\n\n## Notes\n\nA pack.\n",
            );
        }
        let mut config = json!({
            "signing":{"mode":"git","emailDomain":"example.org"}, "test":test,
            "staticChecks":{"rust/check":"git --version"},
            // These runs prove each step, mutation and test-first included, so both are on.
            "mutation":{"mode":"on"},
            "testFirst":{"mode":"on"}
        });
        if practice {
            config["packs"] =
                json!({"use":[],"external":[{"id":"sample","path":"tools/sample-pack"}]});
        }
        let base = repo.commit(".adlc/config.json", &config.to_string());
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
        if config_only {
            repo.commit(".prettierignore", "dist/\n");
        } else if behavior {
            repo.commit(
                "src/lib.rs",
                if request.is_some() {
                    if red_head {
                        "pub fn answer() -> u32 { 41 }\npub fn extra() -> u32 { 0 }\n"
                    } else {
                        "pub fn answer() -> u32 { 42 }\npub fn extra() -> u32 { 0 }\n"
                    }
                } else if red_head {
                    "pub fn answer() -> u32 { 41 }\n"
                } else if broken_legacy {
                    "pub fn answer() -> u32 { 42 }\npub fn legacy() -> u32 { 1 }\n"
                } else {
                    "pub fn answer() -> u32 { 42 }\n"
                },
            );
            if !untested {
                repo.commit(
                    "tests/expected.rs",
                    if hollow {
                        "#[test]\nfn expected() { assert!(true); }\n"
                    } else {
                        TEST
                    },
                );
            }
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
        let judge = adlc_conformance::core::HarnessJudge::answering([if auto_approval {
            json!({"verdicts":[
                {"signal":"behavior-change","verdict":"add","reason":"synthetic diff"},
                {"signal":"unclear-request","verdict":"none","reason":"clear request"}
            ]})
        } else {
            json!({"verdicts":[
                {"signal":"behavior-change","verdict":if behavior {"add"} else {"none"},"reason":"synthetic diff"}
            ]})
        }]);
        let mut responses = Vec::new();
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
        if auto_approval {
            host.respond_path("/user", 200, json!({"login":"runner"}));
            host.respond(json!([]));
            git(
                &repo.0,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    "https://github.com/example/project.git",
                ],
            );
        }
        let mut run = Self {
            repo,
            base,
            id: String::new(),
            models,
            judge: std::cell::RefCell::new(judge),
            host,
            tail: false,
            real_cargo: false,
        };
        let reply = run.call_request(&["start"], request);
        assert_eq!(reply["step"], "plan", "{reply}");
        run.id = reply["run"].as_str().unwrap().into();
        let reply = run.call(&["done"]);
        assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
        support::planning::write_plan(&run.repo.0, &run.id);
        let folder = run.repo.0.join(format!(
            ".adlc/changes/{}",
            adlc_evidence::run_folder::name(&run.id, None)
        ));
        let path = folder.join("ticket.json");
        let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        ticket["request"] =
            json!({"text":run.state()["request"],"source":{"kind":"retroactive","ref":null}});
        if !behavior {
            ticket["signals"] = json!([]);
            ticket["tests"] = json!({"required":false,"skipReason":"Documentation only"});
        }
        std::fs::write(path, ticket.to_string()).unwrap();
        let with_test = |spec: String| {
            if plan_test {
                spec.replace(
                    "### Test plan\n",
                    "### Test plan\nTest: `tests/repair.rs`\n",
                )
            } else {
                spec
            }
        };
        let with_practice = |spec: String| {
            if practice {
                spec.replace(
                    "\n---",
                    "\n## Evidence\n| Id | Outcome | Action | Target | File | Expectation or reason |\n|---|---|---|---|---|---|\n| E1 | 1 | create | | `evals/proof.txt` | Rows export. |\n\n---",
                )
            } else {
                spec
            }
        };
        let spec =
            // A request that names an extra answer plans it as extra work; any other
            // request only certifies the commits.
            if request.is_some_and(|text| text.contains("extra")) {
                "# Answers\n\n## Intent\nProvide the requested answers.\n\n## Done when\nThe existing answer returns forty-two.\nNot built yet: an extra answer returns seven.\n\n## Out of scope\n- Other answers.\n\n---\n\n## Appendix\n\n### Checks\nCheck 1: `cargo test --offline --test expected`\nCheck 2: `cargo test --offline --test extra`\n".into()
            } else if request.is_some() {
                "# Answers\n\n## Intent\nProvide the requested answers.\n\n## Done when\nThe existing answer returns forty-two.\n\n## Out of scope\n- Other answers.\n\n---\n\n## Appendix\n\n### Checks\nCheck 1: `cargo test --offline --test expected`\n".into()
            } else {
                with_test(support::planning::SPEC.replace("cargo test", "git version"))
            }
            .replace("\n---", "\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---")
            .replace("- Rows export as plain text.", if preserved {
                "- Rows export as plain text.\n- No new test: The change renames a private helper and keeps every behavior.\n- Keeps: Exported rows remain plain text."
            } else if config_only {
                "- Rows export as plain text.\n- No new test: The existing checks cover the configuration."
            } else {
                "- Rows export as plain text."
            });
        let spec = if existing && preserved {
            spec.replace(
                "## Quality repairs\nNone.",
                "## Quality repairs\nNone.\n\n## Changed tests\n- `tests/expected.rs`: the expectation follows the new answer.",
            )
        } else {
            spec
        };
        std::fs::write(folder.join("spec.md"), with_practice(spec)).unwrap();
        if practice {
            std::fs::write(
                folder.join("practices.json"),
                json!({"schema":"adlc.practices/1","practices":[{
                    "id":"sample/proof","records":[{
                        "id":"E1","outcome":1,"action":"create","path":"evals/proof.txt",
                        "expect":"Rows export."
                    }]
                }]})
                .to_string(),
            )
            .unwrap();
        }
        run.commit_all();
        if stop_before_plan_done {
            return run;
        }
        let planned = run.call(&["done"]);
        assert_eq!(planned["step"], "questions", "{planned}");
        let approved = run.call(&["done"]);
        assert_eq!(approved["step"], "plan-approval", "{approved}");
        if approve {
            support::signing::approve_signal_plan(&run.repo.0, &run.id);
            // A behavior change schedules premortem. The stand-in harness subagent answers it
            // with no item, and the run reaches base-proof.
            let reply = run.call(&["done"]);
            assert_eq!(reply["step"], "base-proof", "{reply}");
        }
        run
    }
    pub fn call(&self, args: &[&str]) -> Value {
        self.call_request(args, None)
    }
    /// Answers question `question` with `text`, as the owner's relay does.
    pub fn call_answer(&self, question: &str, text: &str) -> Value {
        self.call_packet(
            &["answer"],
            None,
            json!({"question": question, "text": text}),
        )
    }
    /// Sends op `op` with the fields of `extra`, such as a `tool-before` tool call.
    pub fn call_with(&self, op: &str, extra: Value) -> Value {
        self.call_packet(&[op], None, extra)
    }
    fn call_request(&self, args: &[&str], request: Option<&str>) -> Value {
        self.call_packet(args, request, json!({}))
    }
    fn call_packet(&self, args: &[&str], request: Option<&str>, extra: Value) -> Value {
        let settings = self.repo.0.join(".git/existing-settings.json");
        std::fs::write(
            &settings,
            json!({"pullRequest":{"hold":!self.tail}}).to_string(),
        )
        .unwrap();
        let path = if self.real_cargo {
            None
        } else {
            Some(crate::fake_cargo::path_env())
        };
        let model_url = self.models.url();
        let mut env = vec![
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_AI_GATEWAY_URL", model_url.as_str()),
            ("AI_GATEWAY_API_KEY", "synthetic-model-value"),
            ("GH_TOKEN", "synthetic-host-value"),
            ("GITHUB_API_URL", &self.host.url),
            // The push URL is a local mirror, so name the repository explicitly.
            ("GITHUB_REPOSITORY", "example/project"),
        ];
        if let Some(path) = path.as_deref() {
            env.push(("PATH", path));
        }
        let mut serve = adlc_conformance::core::Serve::start_with_env(
            std::path::Path::new(support::BIN),
            &self.repo.0,
            &env,
        )
        .unwrap();
        let mut packet =
            json!({"op":args[0],"session":"existing-steps","id":"1","request":request});
        for (key, value) in extra.as_object().into_iter().flatten() {
            packet[key] = value.clone();
        }
        if request.is_some() {
            // A named builder gets the brief without a fallback role preamble.
            packet["harness"] = json!({"modelNaming":"gateway","agents":["builder"]});
        }
        let mut reply = if matches!(args[0], "start" | "done") {
            self.judge
                .borrow_mut()
                .ask(&mut serve, packet, std::time::Duration::from_secs(30))
        } else {
            serve
                .ask(&packet.to_string(), std::time::Duration::from_secs(30))
                .unwrap()
        };
        if args == ["start"]
            && reply["questions"][0]["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("retroactive-choice-"))
        {
            reply = serve
                .ask(
                    &json!({"op":"answer","session":"existing-steps","id":"1","question":reply["questions"][0]["id"],"text":"These commits"}).to_string(),
                    std::time::Duration::from_secs(30),
                )
                .unwrap();
        }
        if args == ["start"]
            && let Some(run) = reply["run"].as_str()
        {
            // The scenario's harness has subagents, as the shipped adapters report.
            crate::review_harness::report_subagents(
                &self.repo.0.join(".git/adlc-next/runs").join(run),
            );
        }
        if args == ["done"]
            && crate::review_harness::answer(&self.repo.0, &reply, &self.models.url())
        {
            return self.call(args);
        }
        reply
    }
    pub fn dir(&self) -> PathBuf {
        self.repo.0.join(".git/adlc-next/runs").join(&self.id)
    }
    pub fn respond_pull(&self, head: &str, draft: bool, body: &str) {
        self.host.respond(json!([{
            "number": 7,
            "html_url": "https://github.com/example/project/pull/7",
            "head": {"ref": "change", "sha": head, "repo": {"full_name": "example/project"}},
            "state": "open",
            "merged_at": null,
            "draft": draft,
            "title": "Synthetic change",
            "body": body,
        }]));
    }
    pub fn spec_body(&self, head: &str) -> String {
        let run_folder = adlc_evidence::run_folder::name(&self.id, None);
        format!(
            "Synthetic fixture change.\n\n- See [spec](https://github.com/example/project/blob/{head}/.adlc/changes/{run_folder}/spec.md).\n"
        )
    }
    pub fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir().join("state.json")).unwrap()).unwrap()
    }
    pub fn ticket(&self) -> Value {
        serde_json::from_slice(
            &std::fs::read(self.repo.0.join(format!(
                ".adlc/changes/{}/ticket.json",
                adlc_evidence::run_folder::name(&self.id, None)
            )))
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
                "chore(plan): synthetic plan and checks",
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
        let built = self.call(&["done"]);
        assert_eq!(built["step"], "static-checks", "{built}");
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
        self.host.open(&head, &self.id);
        // The closing certificate has already pinned the head checked here.
        let reply = self.call(&["next"]);
        assert_eq!(reply["step"], "pull-request", "{reply}");
        let mut reply = self.call(&["done"]);
        // ADLC writes its footer block into the body file; the agent edits the pull
        // request with it.
        if let Some(next) = reply["refusal"]["next"].as_str()
            && reply["refusal"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("footer block"))
        {
            let path = next.split('`').nth(1).unwrap();
            self.host
                .open_body(&head, &std::fs::read_to_string(path).unwrap());
            reply = self.call(&["done"]);
        }
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["step"].is_null(), "{reply}");
    }
}
