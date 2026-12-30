use super::{commit, reply, support};
use adlc_conformance::core::{HarnessJudge, Serve};
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::{path::Path, path::PathBuf, time::Duration};

struct BuilderRun {
    top: PathBuf,
    run: String,
    serve: Serve,
    _stub: Stub,
    /// The harness judge subagent: `start` and `done` answer its dispatches from this queue.
    judge: HarnessJudge,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl BuilderRun {
    fn new(second_signal: bool) -> (Self, Value) {
        Self::prepare(second_signal, true, false, "")
    }

    fn prepare(
        second_signal: bool,
        test_first: bool,
        base_test: bool,
        changed_tests: &str,
    ) -> (Self, Value) {
        Self::plan(
            Self::start(second_signal, test_first, base_test),
            second_signal,
            test_first,
            changed_tests,
        )
    }

    fn plan(
        (mut fixture, started): (Self, Value),
        second_signal: bool,
        test_first: bool,
        changed_tests: &str,
    ) -> (Self, Value) {
        assert_eq!(started["step"], "plan", "{started}");
        support::planning::write_plan(&fixture.top, &fixture.run);
        if !test_first {
            let path = fixture.top.join(format!(
                ".adlc/changes/{}/ticket.json",
                adlc_evidence::run_folder::name(&fixture.run, None)
            ));
            let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            ticket["signals"] = json!([]);
            std::fs::write(path, ticket.to_string()).unwrap();
        }
        let spec = fixture.top.join(format!(
            ".adlc/changes/{}/spec.md",
            adlc_evidence::run_folder::name(&fixture.run, None)
        ));
        std::fs::write(spec, format!("# Ready\n\n## Intent\nReturn true when ready.\n\n## Done when\nReady is true.\nThe package stays valid.\n\n## Out of scope\n- Other behavior.\n\n{changed_tests}---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git rev-parse --is-inside-work-tree`\n")).unwrap();
        commit(&fixture.top);
        let mut planned = fixture.ask("s", "done", json!({}));
        // A full run waits for a person's plan approval (contract §6), as does a second
        // signal or a changed test.
        if test_first || second_signal || !changed_tests.is_empty() {
            assert_eq!(planned["step"], "plan-approval", "{planned}");
            support::signing::approve_signal_plan(&fixture.top, &fixture.run);
            planned = fixture.ask("s", "done", json!({}));
        }
        assert_eq!(
            planned["step"],
            if test_first { "test-first" } else { "build" },
            "{planned}"
        );
        (fixture, planned)
    }

    fn start(second_signal: bool, test_first: bool, base_test: bool) -> (Self, Value) {
        let base_tests: &[(&str, &str)] = if base_test {
            &[("tests/ready.rs", BASE_TEST)]
        } else {
            &[]
        };
        Self::start_with_base_tests(second_signal, test_first, base_tests)
    }

    fn start_with_base_tests(
        second_signal: bool,
        test_first: bool,
        base_tests: &[(&str, &str)],
    ) -> (Self, Value) {
        let scratch = adlc_conformance::target_scratch!("one-builder");
        let top = scratch.path.clone();
        support::init_repo(&top);
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::create_dir_all(top.join("tests")).unwrap();
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join("Cargo.toml"),
            "[workspace]\n\n[package]\nname = \"builder-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(
            top.join("src/lib.rs"),
            "pub fn ready() -> bool {\n    false\n}\n",
        )
        .unwrap();
        std::fs::write(top.join(".gitignore"), "/target/\n").unwrap();
        for (path, test) in base_tests {
            let file = top.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, test).unwrap();
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "signing":{"mode":if second_signal {"git"} else {"unsigned"}},
                "test":{"command":"cargo test --offline","dataFiles":["testdata/*.jsonl"]},
                "testFirst":{"mode":"on"},
                "signals":{"sensitive-code":{"paths":if second_signal {vec!["tests/**"]} else {vec![]}}}
            })
            .to_string(),
        )
        .unwrap();
        if second_signal {
            support::signing::signal_repo(&top);
        }
        // Generate the lockfile before start without a separate build.
        std::fs::write(
            top.join("Cargo.lock"),
            "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"builder-fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        commit(&top);
        let settings = top.join(".git/settings.json");
        std::fs::write(&settings, r#"{"pullRequest":{"hold":true}}"#).unwrap();
        let mut judge = HarnessJudge::answering([json!({"verdicts":[
            {"signal":"behavior-change","verdict":if test_first {"add"} else {"none"},"reason":"Synthetic behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"Clear outcome"}
        ]})]);
        let mut replies = vec![reply(json!({"findings":[]})), reply(json!({"findings":[]}))];
        if !second_signal && !test_first {
            // The diff judgment of a minimal run.
            judge.push(Some(
                json!({"verdicts":[{"signal":"behavior-change","verdict":"none","reason":"Synthetic docs"}]}),
            ));
        } else {
            replies.push(reply(json!({"findings":[]})));
        }
        let stub = Stub::start(replies);
        let token = ["synthetic", "fixture", "key"].join("-");
        let stub_url = stub.url();
        let path_env = crate::fake_cargo::path_env();
        let serve = Serve::start_with_env(
            Path::new(support::BIN),
            &top,
            &[
                ("ADLC_NEXT_STEP_TABLE", "builtin"),
                ("ADLC_AI_GATEWAY_URL", &stub_url),
                ("AI_GATEWAY_API_KEY", &token),
                ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
                ("PATH", &path_env),
                ("CARGO_BUILD_JOBS", "4"),
            ],
        )
        .unwrap();
        let mut fixture = Self {
            top,
            run: String::new(),
            serve,
            _stub: stub,
            judge,
            _scratch: scratch,
        };
        let mut started = fixture.ask("s", "start", json!({
            "request":if second_signal {"Make ready return true; cover tests/ready.rs"} else {"Make ready return true"}
        }));
        fixture.run = started["run"].as_str().unwrap().into();
        // The scenario's harness has subagents, as the shipped adapters report.
        crate::review_harness::report_subagents(
            &fixture.top.join(".git/adlc-next/runs").join(&fixture.run),
        );
        while let Some(question) = started["questions"].as_array().and_then(|q| q.first()) {
            assert!(
                question["id"].as_str().unwrap().starts_with("not-run-"),
                "{started}"
            );
            started = fixture.ask(
                "s",
                "answer",
                json!({"question":question["id"],"text":"continue"}),
            );
            assert_eq!(started["ok"], true, "{started}");
        }
        (fixture, started)
    }

    fn ask(&mut self, session: &str, op: &str, mut extra: Value) -> Value {
        extra["session"] = json!(session);
        extra["op"] = json!(op);
        let reply = if matches!(op, "start" | "done") {
            self.judge
                .ask(&mut self.serve, extra.clone(), Duration::from_secs(90))
        } else {
            self.serve
                .ask(&extra.to_string(), Duration::from_secs(90))
                .unwrap()
        };
        if op == "done" && crate::review_harness::answer(&self.top, &reply, &self._stub.url()) {
            return self.ask(session, op, extra);
        }
        reply
    }

    fn guard(&mut self, path: &str) -> Value {
        self.ask(
            "b",
            "tool-before",
            json!({
                "parentSession":"s","tool":"write",
                "args":{"filePath":self.top.join(path),"content":"synthetic"}
            }),
        )
    }

    fn red(&mut self, session: &str) -> Value {
        std::fs::write(
            self.top.join("tests/ready.rs"),
            "#[test]\nfn ready_is_true() {\n    assert!(builder_fixture::ready());\n}\n",
        )
        .unwrap();
        commit(&self.top);
        self.ask(session, "done", json!({}))
    }

    fn green(&mut self, session: &str) -> Value {
        std::fs::write(
            self.top.join("src/lib.rs"),
            "pub fn ready() -> bool {\n    true\n}\n",
        )
        .unwrap();
        commit(&self.top);
        self.ask(session, "done", json!({}))
    }

    /// Runs `adlc-next done` in the shell of an OpenCode session without `--session`.
    fn shell_done(&mut self, session: &str) -> Value {
        let top = self.top.clone();
        let stub_url = self._stub.url();
        let token = ["synthetic", "fixture", "key"].join("-");
        let settings = top.join(".git/settings.json");
        let path_env = crate::fake_cargo::path_env();
        let mut reply_number = 0u32;
        self.judge.ask_with(
            |request| {
                let mut command = support::command();
                command
                    .env("ADLC_NEXT_STEP_TABLE", "builtin")
                    .env("ADLC_AI_GATEWAY_URL", &stub_url)
                    .env("AI_GATEWAY_API_KEY", &token)
                    .env("ADLC_NEXT_SETTINGS", &settings)
                    .env("PATH", &path_env)
                    .env("CARGO_BUILD_JOBS", "4")
                    .env("OPENCODE_SESSION_ID", session)
                    .current_dir(&top)
                    .arg("done");
                let replies = request
                    .get("judgeReplies")
                    .or_else(|| request.get("triageReplies"))
                    .and_then(Value::as_object);
                if let Some(replies) = replies {
                    let dir = top.join(".git/adlc-next/test-replies");
                    std::fs::create_dir_all(&dir).unwrap();
                    for (id, text) in replies {
                        reply_number += 1;
                        let path = dir.join(format!("{reply_number}.json"));
                        std::fs::write(&path, text.as_str().unwrap_or_default()).unwrap();
                        command
                            .arg("--triage-reply")
                            .arg(format!("{id}={}", path.display()));
                    }
                }
                let output = command.output().expect("cannot run adlc-next");
                serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
            },
            json!({"session": session, "op": "done"}),
        )
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir().join("state.json")).unwrap()).unwrap()
    }

    fn dir(&self) -> PathBuf {
        self.top.join(".git/adlc-next/runs").join(&self.run)
    }
}

const BASE_TEST: &str = "#[test]\nfn not_ready() {\n    assert!(!builder_fixture::ready());\n}\n";
const NEW_TEST: &str =
    "\n#[test]\nfn new_requirement() {\n    assert!(builder_fixture::ready());\n}\n";
const CHANGED_TESTS: &str = "## Changed tests\n- `tests/ready.rs`: Ready now defaults to true.\n\n";

fn existing_test_signal(f: &BuilderRun) -> bool {
    saved_signals(f)["signals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|signal| signal["id"] == "existing-test-change" && signal["from"] == "diff")
}

fn saved_signals(f: &BuilderRun) -> Value {
    serde_json::from_slice(&std::fs::read(f.dir().join("signals.json")).unwrap()).unwrap()
}

/// A change to an existing test never refuses `done`. The signal records it, and review
/// reads it (contract section 5, "`existing-test-change`"). The step's other checks still
/// apply, such as a test that must fail first.
fn assert_test_change_passes(reply: &Value) {
    assert_ne!(reply["refusal"]["code"], "existing-test-change", "{reply}");
}

#[test]
fn existing_assertion_rewrite_passes_test_first_and_records_the_signal() {
    let (mut f, _) = BuilderRun::prepare(false, true, true, "");
    let rewritten = BASE_TEST.replace("assert!(!", "assert!(");
    std::fs::write(f.top.join("tests/ready.rs"), &rewritten).unwrap();
    commit(&f.top);
    let checked = f.ask("s", "done", json!({}));
    assert_test_change_passes(&checked);
    assert_eq!(checked["step"], "build", "{checked}");
    assert!(existing_test_signal(&f));
}

fn continues(packet: &Value, step: &str) {
    assert_eq!(packet["ok"], true, "{packet}");
    assert_eq!(packet["step"], step, "{packet}");
    assert!(packet.get("phaseIntro").is_none(), "{packet}");
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Continue as the builder in this session; do not dispatch."),
        "{packet}"
    );
    assert!(adlc::steps::word_count(packet["instruction"].as_str().unwrap()) <= 300);
}

#[test]
fn builder_handback_does_not_spend_a_try() {
    if super::fixture::isolated(
        "full_lifecycle::builder_session::builder_handback_does_not_spend_a_try",
    ) {
        return;
    }
    let (mut f, _) = BuilderRun::new(false);
    f.guard("tests/ready.rs");
    continues(&f.ask("b", "next", json!({})), "test-first");
    let refusal = f.ask("b", "done", json!({}));
    assert_eq!(refusal["refusal"]["code"], "not-ready", "{refusal}");
    assert_eq!(f.state()["flail"]["test-first"], 1);
    f.ask("s", "turn-ended", json!({}));
    f.ask("b", "turn-ended", json!({}));
    assert_eq!(
        f.state()["flail"]["test-first"],
        1,
        "builder handback spent a try"
    );
    f.ask("s", "next", json!({}));
    let reply = f.ask("s", "turn-ended", json!({}));
    assert!(reply["nudge"].is_string(), "{reply}");
    assert_eq!(
        f.state()["flail"]["test-first"],
        1,
        "a turn end spent a try"
    );
}

fn hand_back(packet: &Value) {
    assert_eq!(packet["ok"], true, "{packet}");
    assert!(packet.get("phaseIntro").is_none(), "{packet}");
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{packet}"
    );
}

#[test]
fn rust_fixture_one_builder_session_runs_from_test_first_to_mutation() {
    let (mut f, planned) = BuilderRun::new(false);
    assert!(
        planned["instruction"]
            .as_str()
            .unwrap()
            .contains("Dispatch the builder once")
    );
    // One session writes the tests and the code, so its title names both phases.
    assert_eq!(
        planned["dispatch"]["title"], "P3–P4 · Tests + code",
        "{planned}"
    );
    // The main session title reads as in the build step, without the joined agent's wording.
    let title = planned["sessionTitle"]
        .as_str()
        .expect("main session title");
    assert!(title.contains("P4"), "{planned}");
    assert!(!title.contains("P3"), "{planned}");
    assert!(!title.contains("Tests + code"), "{planned}");
    assert!(
        planned["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("call done yourself")
    );
    assert_eq!(f.guard("tests/ready.rs")["decision"], "allow");
    continues(&f.red("b"), "build");
    continues(&f.green("b"), "static-checks");
    continues(&f.ask("b", "done", json!({})), "mutation");
    let reviewed = f.ask("b", "done", json!({}));
    assert_eq!(reviewed["step"], "review", "{reviewed}");
    hand_back(&reviewed);
    assert_eq!(f.state()["builder"], "b");
    let main = f.ask("s", "next", json!({}));
    assert_eq!(main["step"], "review");
    assert!(!main["instruction"].as_str().unwrap().starts_with("Return"));
    let finished = f.ask("s", "done", json!({}));
    assert_eq!(finished["ok"], true, "{finished}");
    assert!(finished["step"].is_null(), "{finished}");
    let chain = adlc_evidence::read_chain(&f.top, &f.run).unwrap();
    let certificate: Value = serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert_eq!(certificate["predicate"]["step"], "certificate");
    assert_eq!(f.state()["status"], "finished");
}

#[test]
fn test_first_insert_into_an_existing_test_file_keeps_one_builder() {
    const LATER_TEST: &str = "\n#[test]\nfn later() {\n    let _ = builder_fixture::ready();\n}\n";
    let base = format!("{BASE_TEST}{LATER_TEST}");
    let (mut f, planned) = BuilderRun::plan(
        BuilderRun::start_with_base_tests(false, true, &[("tests/ready.rs", &base)]),
        false,
        true,
        "",
    );
    assert!(
        planned["instruction"]
            .as_str()
            .unwrap()
            .contains("Dispatch the builder once"),
        "{planned}"
    );
    assert_eq!(f.guard("tests/ready.rs")["decision"], "allow");
    // The new test goes between the two existing tests, so the old lines are no longer a prefix.
    std::fs::write(
        f.top.join("tests/ready.rs"),
        format!("{BASE_TEST}{NEW_TEST}{LATER_TEST}"),
    )
    .unwrap();
    commit(&f.top);
    let packet = f.ask("b", "done", json!({}));
    assert!(existing_test_signal(&f), "{packet}");
    continues(&packet, "build");
    assert_eq!(f.state()["builder"], "b");
    let saved = saved_signals(&f);
    assert!(
        saved["reviewers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reviewer| reviewer == "tests"),
        "{saved}"
    );
}

#[test]
fn second_signal_keeps_two_builder_dispatches() {
    if super::fixture::isolated(
        "full_lifecycle::builder_session::second_signal_keeps_two_builder_dispatches",
    ) {
        return;
    }
    let (mut f, planned) = BuilderRun::new(true);
    assert!(
        !planned["instruction"]
            .as_str()
            .unwrap()
            .contains("Dispatch the builder once")
    );
    assert_eq!(
        planned["dispatch"]["title"], "P3 Test · Write tests",
        "{planned}"
    );
    let title = planned["sessionTitle"]
        .as_str()
        .expect("main session title");
    assert!(title.contains("P3"), "{planned}");
    assert!(!title.contains("P4"), "{planned}");
    assert!(
        !planned["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("call done yourself")
    );
    f.guard("tests/ready.rs");
    continues(&f.ask("b", "next", json!({})), "test-first");
    let packet = f.red("b");
    assert_eq!(packet["step"], "build", "{packet}");
    hand_back(&packet);
    let main = f.ask("s", "next", json!({}));
    assert_eq!(main["dispatch"]["role"], "builder", "{main}");
    assert_eq!(
        main["phaseIntro"], "**P4 Build:** implementing the plan, then running automated checks.",
        "{main}"
    );
    assert!(
        main["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("Build the approved change")
    );
    hand_back(&f.ask("b", "next", json!({})));
    assert_eq!(f.state()["builderStep"], "test-first");
    let again = f.ask("s", "next", json!({}));
    assert!(again.get("phaseIntro").is_none(), "{again}");
    f.ask(
        "c",
        "tool-before",
        json!({
            "parentSession":"s","tool":"read","args":{"filePath":f.top.join("src/lib.rs")}
        }),
    );
    continues(&f.ask("c", "next", json!({})), "build");
    assert_eq!(f.state()["builder"], "c");
    assert_eq!(f.state()["builderStep"], "build");
    // The fresh build session still keeps static checks and mutation in every run.
    continues(&f.green("c"), "static-checks");
    continues(&f.ask("c", "done", json!({})), "mutation");
}

#[test]
fn main_session_next_after_a_continue_gets_the_dispatch() {
    let (mut f, _) = BuilderRun::new(false);
    f.guard("tests/ready.rs");
    continues(&f.red("b"), "build");
    let main = f.ask("s", "next", json!({}));
    assert_eq!(main["step"], "build");
    assert_eq!(
        main["phaseIntro"], "**P4 Build:** implementing the plan, then running automated checks.",
        "{main}"
    );
    assert_eq!(main["dispatch"]["role"], "builder", "{main}");
    assert!(
        main["instruction"]
            .as_str()
            .unwrap()
            .starts_with(support::BUILDER_RUNNING),
        "{main}"
    );
    assert!(adlc::steps::word_count(main["instruction"].as_str().unwrap()) <= 300);
    continues(&f.ask("b", "next", json!({})), "build");
    assert_eq!(f.state()["builder"], "b");
}

#[test]
fn shell_done_in_a_recorded_opencode_child_continues_as_builder_then_hands_back() {
    let (mut f, planned) = BuilderRun::new(false);
    assert_eq!(planned["step"], "test-first", "{planned}");
    assert_eq!(f.guard("tests/ready.rs")["decision"], "allow");
    std::fs::write(
        f.top.join("tests/ready.rs"),
        "#[test]\nfn ready_is_true() {\n    assert!(builder_fixture::ready());\n}\n",
    )
    .unwrap();
    commit(&f.top);
    let continued = f.shell_done("b");
    assert_eq!(f.state()["builder"], "b");
    continues(&continued, "build");
    std::fs::write(
        f.top.join("src/lib.rs"),
        "pub fn ready() -> bool {\n    true\n}\n",
    )
    .unwrap();
    commit(&f.top);
    continues(&f.shell_done("b"), "static-checks");
    continues(&f.shell_done("b"), "mutation");
    let handed = f.shell_done("b");
    assert_eq!(handed["step"], "review", "{handed}");
    hand_back(&handed);
    // A builder that calls done during review is told to return, as with `--session b`.
    let during_review = f.shell_done("b");
    assert_eq!(during_review["step"], "review", "{during_review}");
    hand_back(&during_review);
}

#[test]
fn unrelated_session_is_not_the_builder() {
    for parent in [None, Some("other-holder")] {
        let (mut f, _) = BuilderRun::new(false);
        if let Some(parent) = parent {
            f.ask("b", "tool-before", json!({
                "parentSession":parent,"tool":"read","args":{"filePath":f.top.join("src/lib.rs")}
            }));
        }
        let packet = f.red("b");
        assert_eq!(packet["step"], "build", "{packet}");
        assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
        assert!(
            !packet["instruction"]
                .as_str()
                .unwrap()
                .starts_with("Continue as the builder"),
            "{packet}"
        );
        assert!(f.state().get("builder").is_none());
    }
}

#[test]
fn builder_descendant_and_sibling_do_not_replace_the_builder() {
    let (mut f, _) = BuilderRun::new(false);
    f.guard("tests/ready.rs");
    continues(&f.ask("b", "next", json!({})), "test-first");
    assert_eq!(f.state()["builderStep"], "test-first");
    continues(&f.red("b"), "build");
    for (session, parent, op) in [
        ("x", "b", "status"),
        ("x", "b", "next"),
        ("sibling", "s", "next"),
    ] {
        f.ask(
            session,
            "tool-before",
            json!({
                "parentSession":parent,"tool":"read","args":{"filePath":f.top.join("src/lib.rs")}
            }),
        );
        let packet = f.ask(session, op, json!({}));
        if op == "next" {
            assert!(
                !packet["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with("Continue as the builder")
            );
            assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
        }
        assert_eq!(f.state()["builder"], "b");
        continues(&f.ask("b", "next", json!({})), "build");
    }
    f.ask("x", "next", json!({}));
    f.ask(
        "y",
        "tool-before",
        json!({
            "parentSession":"x","tool":"read","args":{"filePath":f.top.join("src/lib.rs")}
        }),
    );
    let packet = f.ask("y", "next", json!({}));
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert_eq!(packet["waitingFor"], "subagent", "{packet}");
    let instruction = packet["instruction"].as_str().unwrap();
    assert_eq!(
        instruction,
        "A builder is already running for build. Do not dispatch it again. Nothing changed for the owner, so write no message to the owner about it, unless they asked you something. Wait for it to return, then call next."
    );
    assert!(
        !instruction.starts_with("Continue as the builder"),
        "{packet}"
    );
    assert!(
        adlc::steps::word_count(instruction) <= adlc::steps::MAX_INSTRUCTION_WORDS,
        "{instruction}"
    );
    assert_eq!(f.state()["builder"], "b");
    continues(&f.ask("b", "next", json!({})), "build");
}

#[test]
fn status_does_not_name_a_helper_as_builder() {
    let (mut f, _) = BuilderRun::new(false);
    f.ask(
        "helper",
        "tool-before",
        json!({
            "parentSession":"s","tool":"read","args":{"filePath":f.top.join("src/lib.rs")}
        }),
    );
    f.ask("helper", "status", json!({}));
    assert!(f.state().get("builder").is_none());
    f.ask("s", "next", json!({}));
    f.guard("tests/ready.rs");
    continues(&f.ask("b", "next", json!({})), "test-first");
    assert_eq!(f.state()["builder"], "b");
    assert_eq!(f.state()["builderStep"], "test-first");
}

#[test]
fn builder_writes_only_tests_until_test_first_passes() {
    let (mut f, _) = BuilderRun::new(false);
    assert_eq!(f.guard("src/lib.rs")["decision"], "deny");
    assert_eq!(f.guard("tests/ready.rs")["decision"], "allow");
    continues(&f.red("b"), "build");
    assert_eq!(f.guard("src/lib.rs")["decision"], "allow");
    // Build may fix a test that test-first wrote.
    assert_eq!(f.guard("tests/ready.rs")["decision"], "allow");
}

#[test]
fn builder_returns_for_open_questions_and_non_agent_waits() {
    let (mut f, _) = BuilderRun::new(false);
    f.guard("tests/ready.rs");
    continues(&f.red("b"), "build");
    let original = f.state();
    for waiting in ["agent", "owner", "engineer", "ci"] {
        let mut state = original.clone();
        state["waiting_for"] = json!(waiting);
        if waiting == "agent" {
            state["questions"] = json!([{"id":"synthetic","text":"Choose?","options":[]}]);
        }
        std::fs::write(f.dir().join("state.json"), state.to_string()).unwrap();
        hand_back(&f.ask("b", "next", json!({})));
    }
}

fn guard_write(f: &mut BuilderRun, path: &str, content: &str) -> Value {
    let file = f.top.join(path);
    f.ask(
        "b",
        "tool-before",
        json!({"parentSession":"s","tool":"write","args":{"filePath":file,"content":content}}),
    )
}

#[test]
fn build_guard_allows_a_changed_base_test_and_done_records_the_signal() {
    let (mut f, _) = BuilderRun::prepare(false, true, true, "");
    std::fs::write(f.top.join("tests/extra.rs"), NEW_TEST.trim_start()).unwrap();
    commit(&f.top);
    assert_eq!(f.ask("s", "done", json!({}))["step"], "build");

    let rewritten = BASE_TEST.replace("assert!(!", "assert!(");
    for content in [
        format!("{BASE_TEST}{NEW_TEST}"),
        rewritten.clone(),
        format!("{BASE_TEST}\n#[ignore]\n#[test]\nfn later() {{}}\n"),
    ] {
        let reply = guard_write(&mut f, "tests/ready.rs", &content);
        assert_eq!(reply["decision"], "allow", "{reply}");
    }
    std::fs::write(f.top.join("tests/ready.rs"), &rewritten).unwrap();
    assert_test_change_passes(&f.green("s"));
    assert!(existing_test_signal(&f));
}

#[test]
fn build_guard_allows_an_approved_changed_test() {
    let (mut f, _) = BuilderRun::prepare(false, true, true, CHANGED_TESTS);
    std::fs::write(f.top.join("tests/extra.rs"), NEW_TEST.trim_start()).unwrap();
    commit(&f.top);
    assert_eq!(f.ask("s", "done", json!({}))["step"], "build");
    let rewritten = BASE_TEST.replace("assert!(!", "assert!(");
    let allowed = guard_write(&mut f, "tests/ready.rs", &rewritten);
    assert_eq!(allowed["decision"], "allow", "{allowed}");
}

fn guard_call(f: &mut BuilderRun, tool: &str, args: Value) -> Value {
    f.ask(
        "b",
        "tool-before",
        json!({"parentSession":"s","tool":tool,"args":args}),
    )
}

/// The D1h sequence at `test-first`: append new tests after the base tests, fix the
/// appended lines, then restore the file to its `HEAD` text.
#[test]
fn test_first_guard_allows_fixing_appended_tests_and_restoring_the_file() {
    let (mut f, planned) = BuilderRun::prepare(false, true, true, "");
    assert_eq!(planned["step"], "test-first", "{planned}");
    let file = f.top.join("tests/ready.rs");
    let bash = |command: &str| json!({ "command": command });

    // 1. Append new tests after the existing ones.
    let appended = format!("{BASE_TEST}{NEW_TEST}");
    let reply = guard_write(&mut f, "tests/ready.rs", &appended);
    assert_eq!(reply["decision"], "allow", "{reply}");
    std::fs::write(&file, &appended).unwrap();

    // 2. Edit and reformat the appended lines, through each file tool.
    let edit = json!({"filePath":file,"oldString":"fn new_requirement() {","newString":"fn new_requirement_holds() {"});
    let reply = guard_call(&mut f, "edit", edit);
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reformatted = format!(
        "{BASE_TEST}\n#[test]\nfn new_requirement_holds() {{\n    assert!(\n        builder_fixture::ready()\n    );\n}}\n"
    );
    let reply = guard_write(&mut f, "tests/ready.rs", &reformatted);
    assert_eq!(reply["decision"], "allow", "{reply}");
    std::fs::write(&file, &reformatted).unwrap();
    let multi = json!({"filePath":file,"edits":[
        {"oldString":"    assert!(\n        builder_fixture::ready()\n    );\n","newString":"    assert!(builder_fixture::ready());\n"}
    ]});
    let reply = guard_call(&mut f, "multiedit", multi);
    assert_eq!(reply["decision"], "allow", "{reply}");

    // 3. Restore the file to its HEAD text, by each spelling.
    for command in [
        "git checkout HEAD -- tests/ready.rs",
        "git restore --source=HEAD --worktree -- tests/ready.rs",
    ] {
        let reply = guard_call(&mut f, "bash", bash(command));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
    let reply = guard_write(&mut f, "tests/ready.rs", BASE_TEST);
    assert_eq!(reply["decision"], "allow", "{reply}");

    // A real change to a base test passes the guard too; `done` records the signal.
    let rewritten = BASE_TEST.replace("assert!(!", "assert!(");
    let reply = guard_write(&mut f, "tests/ready.rs", &format!("{rewritten}{NEW_TEST}"));
    assert_eq!(reply["decision"], "allow", "{reply}");
    let edit = json!({"filePath":file,"oldString":"assert!(!builder_fixture","newString":"assert!(builder_fixture"});
    let reply = guard_call(&mut f, "edit", edit);
    assert_eq!(reply["decision"], "allow", "{reply}");
    for command in [
        "echo x > tests/ready.rs",
        "git show HEAD:tests/ready.rs > tests/ready.rs",
        "git checkout -- tests/ready.rs",
        "git restore tests/ready.rs",
    ] {
        let reply = guard_call(&mut f, "bash", bash(command));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }

    // After a commit of the append, HEAD holds the new tests. Fixing them and
    // restoring to HEAD or to the base text still pass.
    std::fs::write(&file, &appended).unwrap();
    commit(&f.top);
    let fixed = appended.replace("fn new_requirement()", "fn new_requirement_holds()");
    for content in [fixed.as_str(), appended.as_str(), BASE_TEST] {
        let reply = guard_write(&mut f, "tests/ready.rs", content);
        assert_eq!(reply["decision"], "allow", "{reply}");
    }
    let reply = guard_call(
        &mut f,
        "bash",
        bash("git restore --source=HEAD -- tests/ready.rs"),
    );
    assert_eq!(reply["decision"], "allow", "{reply}");
}

const BASE_DATA: &str = "{\"case\":\"base\"}\n";

/// A run whose base holds `tests/ready.rs` and the test data `testdata/cases.jsonl`, which
/// the base config's `test.dataFiles` names.
fn data_run(changed_tests: &str) -> (BuilderRun, Value) {
    BuilderRun::plan(
        BuilderRun::start_with_base_tests(
            false,
            true,
            &[
                ("tests/ready.rs", BASE_TEST),
                ("testdata/cases.jsonl", BASE_DATA),
            ],
        ),
        false,
        true,
        changed_tests,
    )
}

/// Test data from `test.dataFiles` is writable at test-first, freezes with the tests, and
/// an existing data file follows the `## Changed tests` rule of existing tests.
#[test]
fn test_data_is_written_at_test_first_and_counts_as_an_existing_test() {
    let (mut f, planned) = data_run("");
    assert_eq!(planned["step"], "test-first", "{planned}");
    let may_write = planned["mayWrite"].as_array().unwrap();
    assert!(
        may_write.iter().any(|glob| glob == "testdata/*.jsonl"),
        "{planned}"
    );
    let appended = format!("{BASE_DATA}{{\"case\":\"new\"}}\n");
    for (path, content, decision) in [
        ("testdata/cases.jsonl", appended.as_str(), "allow"),
        ("testdata/cases.jsonl", "{\"case\":\"changed\"}\n", "allow"),
        ("testdata/new.jsonl", "{\"case\":\"new\"}\n", "allow"),
        ("testdata/new.rs", "pub fn new() {}\n", "deny"),
    ] {
        let reply = guard_write(&mut f, path, content);
        assert_eq!(reply["decision"], decision, "{path}: {reply}");
    }

    std::fs::write(f.top.join("tests/extra.rs"), NEW_TEST.trim_start()).unwrap();
    std::fs::write(f.top.join("testdata/new.jsonl"), "{\"case\":\"new\"}\n").unwrap();
    commit(&f.top);
    let built = f.ask("s", "done", json!({}));
    assert_eq!(built["step"], "build", "{built}");

    // A changed line in base test data records the signal, as a changed existing test does.
    std::fs::write(
        f.top.join("testdata/cases.jsonl"),
        "{\"case\":\"changed\"}\n",
    )
    .unwrap();
    assert_test_change_passes(&f.green("s"));
    assert!(existing_test_signal(&f));
}

#[test]
fn an_approved_changed_test_data_file_may_change() {
    let (mut f, planned) = data_run(
        "## Changed tests\n- `testdata/cases.jsonl`: The base case now expects ready.\n\n",
    );
    assert_eq!(planned["step"], "test-first", "{planned}");
    let allowed = guard_write(&mut f, "testdata/cases.jsonl", "{\"case\":\"changed\"}\n");
    assert_eq!(allowed["decision"], "allow", "{allowed}");
}
