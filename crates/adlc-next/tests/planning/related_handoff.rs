use adlc_core::related_handoff::{Binding, select};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

fn binding() -> Binding {
    Binding {
        step: "build".into(),
        position: 2,
        tree: "tree-a".into(),
        base: "base-a".into(),
        config: "config-a".into(),
        frozen: Some("proof-a".into()),
        input: json!({"uncertain": ["src/item.rs"]}),
    }
}

fn packet_id(dir: &Path) -> String {
    let record: Value =
        serde_json::from_slice(&fs::read(dir.join("related-tests-pending.json")).unwrap()).unwrap();
    record["id"].as_str().unwrap().into()
}

fn check(
    dir: &Path,
    binding: &Binding,
    replies: &BTreeMap<String, String>,
    subagent: bool,
) -> Result<String, adlc_core::refusal::Refusal> {
    let dispatch = |brief: &str| json!({"role":"selector", "brief":brief});
    select(
        dir,
        binding,
        replies,
        subagent.then_some(&dispatch as &dyn Fn(&str) -> Value),
        |reply| {
            if reply == "valid" {
                Ok(reply.into())
            } else {
                Err("not a valid plan".into())
            }
        },
    )
}

#[test]
fn related_handoff_binds_replies_and_keeps_other_dispatches() {
    let scratch = crate::support::scratch_repo("related-handoff");
    let dir = &scratch.path;
    let wait = dir.join("dispatch-wait.json");
    fs::write(&wait, "existing wait").unwrap();
    let no_replies = BTreeMap::new();
    for subagent in [false, true] {
        let original = binding();
        let first = check(dir, &original, &no_replies, subagent).unwrap_err();
        assert_eq!(first.code, "judge-dispatch");
        assert_eq!(first.dispatch.is_some(), subagent);
        assert!(first.next.contains("judgeReplies"));
        if !subagent {
            assert!(first.next.contains("current agent"));
        }
        let id = packet_id(dir);
        for reply in [
            "invalid".to_string(),
            String::new(),
            "x".repeat(64 * 1024 + 1),
        ] {
            let invalid = BTreeMap::from([(id.clone(), reply)]);
            assert!(
                check(dir, &original, &invalid, subagent)
                    .unwrap_err()
                    .message
                    .contains("invalid")
            );
            assert_eq!(packet_id(dir), id);
        }
        let valid = BTreeMap::from([(id.clone(), "valid".into())]);
        for altered in [
            Binding {
                step: "static-checks".into(),
                ..original.clone()
            },
            Binding {
                position: 3,
                ..original.clone()
            },
            Binding {
                tree: "tree-b".into(),
                ..original.clone()
            },
            Binding {
                base: "base-b".into(),
                ..original.clone()
            },
            Binding {
                config: "config-b".into(),
                ..original.clone()
            },
            Binding {
                frozen: Some("proof-b".into()),
                ..original.clone()
            },
            Binding {
                input: json!({"uncertain": ["src/other.rs"]}),
                ..original.clone()
            },
        ] {
            assert!(check(dir, &altered, &valid, subagent).is_err());
            assert_ne!(packet_id(dir), id);
            assert!(check(dir, &original, &valid, subagent).is_err());
            assert_ne!(packet_id(dir), id);
        }
        let fresh = packet_id(dir);
        assert_eq!(
            check(
                dir,
                &original,
                &BTreeMap::from([(fresh, "valid".into())]),
                subagent
            )
            .unwrap(),
            "valid"
        );
        assert!(check(dir, &original, &valid, subagent).is_err());
        fs::remove_file(dir.join("related-tests-pending.json")).unwrap();
        assert_eq!(fs::read_to_string(&wait).unwrap(), "existing wait");
    }
    frozen_path_rows();
    cli_reply_rows();
    #[cfg(unix)]
    engine_selection_rows();
    #[cfg(unix)]
    failed_selection_rows();
    #[cfg(unix)]
    subagent_hand_back_rows();
}

/// A frozen path remains required even when its file is missing. This checks selection,
/// before the build's separate frozen-drift check.
fn frozen_path_rows() {
    use adlc_core::related_handoff::required_frozen_paths;

    let scratch = crate::support::scratch_repo("related-frozen-paths");
    let dir = &scratch.path;
    let frozen = dir.join("tests/frozen.rs");
    fs::create_dir_all(frozen.parent().unwrap()).unwrap();
    let state_path = dir.join("state.json");
    let state = r#"{"flail":{"build":0},"questions":[]}"#;
    fs::write(&state_path, state).unwrap();
    let tree = "a".repeat(40);
    let hash = "b".repeat(64);
    for (label, digest, exists, required) in [
        ("existing frozen file", hash.as_str(), true, true),
        ("deleted frozen entry", "deleted", true, false),
        ("missing frozen file", hash.as_str(), false, true),
    ] {
        if exists {
            fs::write(&frozen, "synthetic test").unwrap();
        } else if frozen.exists() {
            fs::remove_file(&frozen).unwrap();
        }
        assert_eq!(frozen.is_file(), exists, "{label}");
        let input = json!({"frozenFiles":[{"path":"tests/frozen.rs","sha256":digest}]});
        let paths = required_frozen_paths(&input).unwrap();
        assert_eq!(
            paths,
            if required {
                vec!["tests/frozen.rs"]
            } else {
                vec![]
            },
            "{label}"
        );
        let request = Binding {
            tree: tree.clone(),
            input,
            ..binding()
        };
        let empty = BTreeMap::new();
        let validate = |reply: &str| adlc_packs::related_plan::parse(reply, &tree, Some(&paths));
        let first = select(dir, &request, &empty, None, validate).unwrap_err();
        assert_eq!(first.code, "judge-dispatch", "{label}");
        // The task names the tree to copy and each path that the plan must list.
        assert!(first.next.contains(&tree), "{label}: {first:?}");
        assert_eq!(
            first.next.contains("[\"tests/frozen.rs\"]"),
            required,
            "{label}: {first:?}"
        );
        let id = packet_id(dir);
        // The reply deliberately names another test, not the frozen path.
        let reply = json!({"schema":"adlc.related-tests/1", "tree":tree,
            "commands":[{"command":"node --test tests/other.js", "reason":"Other test", "tests":[{"path":"tests/other.js"}]}]}).to_string();
        let replies = BTreeMap::from([(id.clone(), reply)]);
        let result = select(dir, &request, &replies, None, |reply| {
            adlc_packs::related_plan::parse(reply, &tree, Some(&paths))
        });
        if required {
            let refusal = result.unwrap_err();
            assert_eq!(refusal.code, "judge-dispatch", "{label}");
            assert!(
                refusal.message.contains("tests/frozen.rs"),
                "{label}: {refusal:?}"
            );
            assert_eq!(packet_id(dir), id, "{label}: the request stays open");
            fs::remove_file(dir.join("related-tests-pending.json")).unwrap();
        } else {
            assert!(result.is_ok(), "{label}: {result:?}");
            assert!(!dir.join("related-tests-pending.json").exists(), "{label}");
        }
        // A validation refusal neither edits the run's try count nor opens an owner question.
        assert_eq!(fs::read_to_string(&state_path).unwrap(), state, "{label}");
    }
}

fn cli_reply_rows() {
    let scratch = crate::support::scratch_repo("related-handoff-cli");
    let repo = &scratch.path;
    fs::write(repo.join("reply.json"), "{}").unwrap();
    fs::write(repo.join("large.json"), vec![b'x'; 256 * 1024 + 1]).unwrap();
    for (args, expected) in [
        (vec!["--triage-reply", "ab=reply.json"], 1), // parsed; no run exists
        (vec!["--judge-reply", "ab=reply.json"], 1),  // the old alias still works
        (vec!["--triage-reply", "ab=missing.json"], 2),
        (vec!["--judge-reply", "ab=large.json"], 2),
        (
            vec![
                "--triage-reply",
                "ab=reply.json",
                "--judge-reply",
                "ab=reply.json",
            ],
            2,
        ),
        (vec!["--triage-reply", "invalid=reply.json"], 2),
    ] {
        let out = crate::support::command()
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .current_dir(repo)
            .arg("done")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[cfg(unix)]
fn engine_selection_rows() {
    use crate::scenario::Scenario;
    use crate::support::git;
    let mut scenario = Scenario::with_files(
        "related-selection-engine",
        false,
        "No new test needed",
        &[
            (
                ".adlc/config.json",
                r#"{"test":{"command":"sh ./selected.sh","selection":"related"}}"#,
            ),
            ("selected.sh", "printf 'selected\\n' >> .git/selected-ran\n"),
            ("appendix.sh", "printf 'appendix\\n' >> .git/appendix-ran\n"),
        ],
    );
    scenario.spec("sh ./appendix.sh", "git --version");
    assert_eq!(scenario.done()["step"], "build");
    let source = scenario.top.join("src/lib.rs");
    let original = fs::read_to_string(&source).unwrap();
    fs::write(&source, format!("{original}\n// changed implementation\n")).unwrap();
    git(&scenario.top, &["add", "src/lib.rs"]);
    git(
        &scenario.top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "change source",
        ],
    );
    let first = scenario.done();
    assert_eq!(first["refusal"]["code"], "judge-dispatch", "{first}");
    assert!(first["refusal"]["dispatch"].is_null(), "{first}");
    let old = packet_id(&scenario.state());
    let packet = scenario.ask("next", json!({}));
    assert!(packet["dispatch"].is_null(), "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .contains("selection"),
        "{packet}"
    );
    assert!(!scenario.top.join(".git/selected-ran").exists());
    assert!(!scenario.top.join(".git/appendix-ran").exists());
    let repo = adlc_core::git::discover(&scenario.top).unwrap();
    let run = scenario.run.clone();
    let state = || adlc_core::state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(state().flail.get("build"), None);
    assert!(state().questions.is_empty());
    let tree = git(&scenario.top, &["rev-parse", "HEAD^{tree}"]);
    let plan = |tree: &str| {
        json!({"schema":"adlc.related-tests/1", "tree":tree,
        "commands":[{"command":"sh ./selected.sh tests/passing.rs", "reason":"Check the changed behavior", "tests":[{"path":"tests/passing.rs"}]}],
        "uncertainty":"Custom execution is unverified"}).to_string()
    };
    fs::write(&source, format!("{original}\n// newer implementation\n")).unwrap();
    git(&scenario.top, &["add", "src/lib.rs"]);
    git(
        &scenario.top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "change source again",
        ],
    );
    let stale_replies = BTreeMap::from([(old.clone(), plan(&tree))]);
    let stale = scenario.ask("done", json!({"judgeReplies":stale_replies}));
    assert_eq!(stale["refusal"]["code"], "judge-dispatch", "{stale}");
    assert_ne!(packet_id(&scenario.state()), old);
    assert_eq!(state().flail.get("build"), None);
    assert!(!scenario.top.join(".git/selected-ran").exists());
    assert!(!scenario.top.join(".git/appendix-ran").exists());
    let tree = git(&scenario.top, &["rev-parse", "HEAD^{tree}"]);
    for (label, commands, reason) in [
        ("no commands", json!([]), "no commands"),
        (
            "broad command",
            json!([{"command":"sh ./selected.sh", "reason":"Changed behavior", "tests":[{"path":"tests/passing.rs"}]}]),
            "broad",
        ),
        (
            "inline shell",
            json!([{"command":"sh -c true", "reason":"Changed behavior", "tests":[{"path":"tests/passing.rs"}]}]),
            "shell",
        ),
    ] {
        let current = packet_id(&scenario.state());
        let answer = json!({"schema":"adlc.related-tests/1", "tree":tree, "commands":commands, "uncertainty":"Selection needs review"}).to_string();
        let replies = BTreeMap::from([(current.clone(), answer)]);
        let invalid = scenario.ask("done", json!({"judgeReplies":replies}));
        assert_eq!(
            invalid["refusal"]["code"], "judge-dispatch",
            "{label}: {invalid}"
        );
        let message = invalid["refusal"]["message"].as_str().unwrap();
        assert!(
            message.to_lowercase().contains(reason),
            "{label}: {invalid}"
        );
        assert_ne!(packet_id(&scenario.state()), current, "{label}");
        assert_eq!(state().flail.get("build"), None, "{label}");
        assert!(state().questions.is_empty(), "{label}");
        assert!(!scenario.top.join(".git/selected-ran").exists(), "{label}");
        assert!(!scenario.top.join(".git/appendix-ran").exists(), "{label}");
    }
    let current = packet_id(&scenario.state());
    let reply = scenario.ask("done", json!({"judgeReplies":{current:plan(&tree)}}));
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert!(scenario.top.join(".git/selected-ran").exists());
    assert!(scenario.top.join(".git/appendix-ran").exists());
}

/// A failed custom command on an unchanged tree. Each row: the action, the reply, whether the
/// check runs, and what the refusal or the open handover says. The owner's retry runs the check
/// again. A new selection for the same tree must keep the failed command, and the same failure
/// after the retry asks the owner at once.
#[cfg(unix)]
fn failed_selection_rows() {
    use crate::scenario::Scenario;
    use crate::support::git;
    let mut scenario = Scenario::with_files(
        "related-selection-failed",
        false,
        "No new test needed",
        &[
            (
                ".adlc/config.json",
                r#"{"test":{"command":"sh ./selected.sh","selection":"related"}}"#,
            ),
            ("selected.sh", "printf 'selected\\n' >> .git/selected-ran\n"),
            (
                "failing.sh",
                "printf 'failing\\n' >> .git/failing-ran\nexit 1\n",
            ),
        ],
    );
    scenario.spec("git --version", "git --version");
    assert_eq!(scenario.done()["step"], "build");
    let source = scenario.top.join("src/lib.rs");
    let original = fs::read_to_string(&source).unwrap();
    fs::write(&source, format!("{original}\n// changed implementation\n")).unwrap();
    git(&scenario.top, &["add", "src/lib.rs"]);
    git(
        &scenario.top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "change source",
        ],
    );
    let tree = git(&scenario.top, &["rev-parse", "HEAD^{tree}"]);
    let failing = "sh ./failing.sh tests/passing.rs";
    let command = |command: &str| json!({"command":command, "reason":"Check the changed behavior", "tests":[{"path":"tests/passing.rs"}]});
    let both = json!([
        command(failing),
        command("sh ./selected.sh tests/passing.rs")
    ]);
    let dropped = json!([command("sh ./selected.sh tests/passing.rs")]);
    let ran = |top: &Path| {
        fs::read_to_string(top.join(".git/failing-ran")).map_or(0, |text| text.lines().count())
    };
    // (name, action, plan reply, the check runs, refusal code, text that the refusal or the
    // open handover holds)
    type Row = (
        &'static str,
        &'static str,
        Option<Value>,
        bool,
        &'static str,
        &'static str,
    );
    // A failed test command at `build` runs its checks again on a repeat on the same tree, so
    // the agent's repeat asks for the selection again (contract §7.2, "Rules for `done`: an
    // unchanged repeat").
    let rows: [Row; 5] = [
        (
            "ask",
            "done",
            None,
            false,
            "judge-dispatch",
            "Related-test selection",
        ),
        (
            "custom fails",
            "done",
            Some(both.clone()),
            true,
            "not-ready",
            "The core could not verify the custom command `sh ./failing.sh tests/passing.rs`",
        ),
        (
            "agent repeat",
            "done",
            None,
            false,
            "judge-dispatch",
            "Keep each command of this JSON list unchanged in the plan: [\"sh ./failing.sh tests/passing.rs\"]",
        ),
        (
            "drops the failed command",
            "done",
            Some(dropped),
            false,
            "judge-dispatch",
            "leaves out `sh ./failing.sh tests/passing.rs`, which failed in the last check on this tree",
        ),
        (
            "same failure again",
            "done",
            Some(both),
            true,
            "not-ready",
            "The core could not verify the custom command `sh ./failing.sh tests/passing.rs`",
        ),
    ];
    for (name, action, plan, runs, code, text) in rows {
        let before = ran(&scenario.top);
        if action == "retry" {
            let answer = scenario.ask(
                "answer",
                json!({"question":"handover-build","text":"retry"}),
            );
            assert_eq!(answer["ok"], true, "{name}: {answer}");
        }
        let extra = match plan {
            Some(commands) => {
                let id = packet_id(&scenario.state());
                let reply =
                    json!({"schema":"adlc.related-tests/1", "tree":tree, "commands":commands})
                        .to_string();
                json!({"judgeReplies":{id:reply}})
            }
            None => json!({}),
        };
        let reply = scenario.ask("done", extra);
        assert_eq!(reply["refusal"]["code"], code, "{name}: {reply}");
        assert_eq!(ran(&scenario.top) > before, runs, "{name}: {reply}");
        let next = scenario.ask("next", json!({}));
        let said = format!(
            "{} {} {}",
            reply["refusal"]["message"].as_str().unwrap_or_default(),
            reply["refusal"]["next"].as_str().unwrap_or_default(),
            next["questions"][0]["text"].as_str().unwrap_or_default()
        );
        assert!(said.contains(text), "{name}: {said}");
    }
    let repo = adlc_core::git::discover(&scenario.top).unwrap();
    let st = adlc_core::state::load(&repo.common_dir, &scenario.run).unwrap();
    // Both failures counted a try, and no repeat asked the owner.
    assert_eq!(st.flail.get("build").copied(), Some(2), "{:?}", st.flail);
    assert!(
        !st.questions.iter().any(|q| q.id == "handover-build"),
        "{:?}",
        st.questions
    );
}

/// A builder subagent cannot start the selection judge. Its `done` returns it to the main agent
/// without the dispatch, and the main agent's next packet holds the dispatch. The judge's reply
/// then passes in one `done`.
#[cfg(unix)]
fn subagent_hand_back_rows() {
    use crate::scenario::Scenario;
    use crate::support::git;
    let mut scenario = Scenario::with_files(
        "related-selection-hand-back",
        false,
        "No new test needed",
        &[
            (
                ".adlc/config.json",
                r#"{"test":{"command":"sh ./selected.sh","selection":"related"}}"#,
            ),
            ("selected.sh", "printf 'selected\\n' >> .git/selected-ran\n"),
            ("appendix.sh", "printf 'appendix\\n' >> .git/appendix-ran\n"),
        ],
    );
    scenario.spec("sh ./appendix.sh", "git --version");
    assert_eq!(scenario.done()["step"], "build");
    let source = scenario.top.join("src/lib.rs");
    let original = fs::read_to_string(&source).unwrap();
    fs::write(&source, format!("{original}\n// changed implementation\n")).unwrap();
    git(&scenario.top, &["add", "src/lib.rs"]);
    git(
        &scenario.top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "change source",
        ],
    );
    let repo = adlc_core::git::discover(&scenario.top).unwrap();
    let run = scenario.run.clone();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run);
    let state = || adlc_core::state::load(&repo.common_dir, &run).unwrap();
    adlc_core::state::record_parent(&repo.common_dir, "builder-scenario", "main-agent").unwrap();
    let mut st = state();
    st.capabilities.insert("subagents".into(), true);
    st.root_session = Some("main-agent".into());
    st.session = "main-agent".into();
    st.builder = None;
    adlc_core::state::save_atomic(&dir, &st).unwrap();

    // A judge offered in the main agent's refusal is tracked while it works.
    let refusal = scenario.ask_as("main-agent", "done", json!({}));
    assert_eq!(refusal["refusal"]["dispatch"]["role"], "judge", "{refusal}");
    let offer: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(offer["role"], "judge", "{offer}");
    assert_eq!(offer["holder"], "main-agent", "{offer}");
    let call = scenario.ask_as(
        "main-agent",
        "tool-before",
        json!({"parentSession":null,"tool":"task","args":{"prompt":"Pick tests"}}),
    );
    assert_eq!(call["decision"], "allow", "{call}");
    let issued: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert!(issued["issuedAt"].is_u64(), "{issued}");
    for _ in 0..5 {
        scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
        assert!(state().questions.is_empty());
        assert_eq!(state().nudges.get("build"), None);
    }
    // A late turn end from the builder is not the judge's return.
    let mut st = state();
    st.builder = Some("builder-scenario".into());
    st.builder_step = Some("build".into());
    adlc_core::state::save_atomic(&dir, &st).unwrap();
    scenario.ask_as(
        "builder-scenario",
        "turn-ended",
        json!({"parentSession":"main-agent"}),
    );
    let waiting: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(waiting["returned"], false, "{waiting}");
    let mut st = state();
    st.builder = None;
    adlc_core::state::save_atomic(&dir, &st).unwrap();

    // An invalid answer returns the judge even without a child turn-end event. The next
    // selection starts a new bounded wait instead of inheriting the returned record.
    let id = packet_id(&scenario.state());
    let invalid = scenario.ask_as("main-agent", "done", json!({"judgeReplies":{id:"invalid"}}));
    assert_eq!(invalid["refusal"]["code"], "judge-dispatch", "{invalid}");
    let returned: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(returned["returned"], true, "{returned}");
    let call = scenario.ask_as(
        "main-agent",
        "tool-before",
        json!({"parentSession":null,"tool":"task","args":{"prompt":"Pick tests again"}}),
    );
    assert_eq!(call["decision"], "allow", "{call}");
    let mut wait: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(wait["returned"], false, "{wait}");
    for _ in 0..5 {
        scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
        assert!(state().questions.is_empty());
        assert_eq!(state().nudges.get("build"), None);
    }

    // A judge that never returns cannot hold the run forever.
    wait["issuedAt"] = json!(
        wait["issuedAt"]
            .as_u64()
            .unwrap()
            .saturating_sub(31 * 60_000)
    );
    fs::write(dir.join("dispatch-wait.json"), wait.to_string()).unwrap();
    for _ in 0..4 {
        scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
    }
    // After planning, spent reminders get a round instead of an owner question.
    let after_spent = state();
    assert!(
        after_spent.questions.is_empty(),
        "{:?}",
        after_spent.questions
    );
    assert!(!after_spent.rounds.is_empty(), "{:?}", after_spent.rounds);
    assert_eq!(after_spent.waiting_for, adlc_core::state::WaitingFor::Agent);

    // The first done adopts the builder. Its refusal must hand the judge back even though
    // rollback restores the main agent as holder.
    let returned = scenario.done();
    assert_eq!(returned["refusal"]["code"], "judge-dispatch", "{returned}");
    assert!(returned["refusal"]["dispatch"].is_null(), "{returned}");
    assert!(
        returned["refusal"]["next"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{returned}"
    );
    assert_eq!(state().flail.get("build"), None);
    assert!(state().questions.is_empty());
    let after_rollback = state();
    assert_eq!(after_rollback.session, "main-agent");
    assert!(after_rollback.builder.is_none());
    // A builder whose selection is pending has been told to return, not to continue.
    let mut st = state();
    st.session = "builder-scenario".into();
    st.builder = Some("builder-scenario".into());
    st.builder_step = Some("build".into());
    adlc_core::state::save_atomic(&dir, &st).unwrap();
    let packet = scenario.ask("next", json!({}));
    assert!(packet["dispatch"].is_null(), "{packet}");
    for _ in 0..5 {
        let end = scenario.ask("turn-ended", json!({"harness":"opencode"}));
        assert!(end["nudge"].is_null(), "{end}");
        assert!(state().questions.is_empty());
        assert_eq!(state().nudges.get("build"), None);
    }
    // The main agent can call done while the builder still holds the run. It takes
    // the run back so the judge's bounded wait works without an intervening next.
    let direct = scenario.ask_as("main-agent", "done", json!({}));
    assert_eq!(direct["refusal"]["dispatch"]["role"], "judge", "{direct}");
    assert_eq!(state().session, "main-agent");
    let offer: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(offer["holder"], "main-agent", "{offer}");
    let call = scenario.ask_as(
        "main-agent",
        "tool-before",
        json!({"parentSession":null,"tool":"task","args":{"prompt":"Pick tests"}}),
    );
    assert_eq!(call["decision"], "allow", "{call}");
    let waiting = scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
    assert!(waiting["wakeAfterMs"].as_u64().is_some(), "{waiting}");
    for _ in 0..4 {
        scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
        assert!(state().questions.is_empty());
        assert_eq!(state().nudges.get("build"), None);
    }
    scenario.ask_as(
        "judge-scenario",
        "turn-ended",
        json!({"parentSession":"main-agent"}),
    );

    // Restore the real post-rollback state: the builder was never recorded in run state.
    adlc_core::state::save_atomic(&dir, &after_rollback).unwrap();
    let returned = scenario.done();
    assert_eq!(returned["refusal"]["code"], "judge-dispatch", "{returned}");
    assert!(returned["refusal"]["dispatch"].is_null(), "{returned}");
    let direct = scenario.ask_as("main-agent", "done", json!({}));
    assert_eq!(direct["refusal"]["dispatch"]["role"], "judge", "{direct}");
    let call = scenario.ask_as(
        "main-agent",
        "tool-before",
        json!({"parentSession":null,"tool":"task","args":{"prompt":"Pick tests"}}),
    );
    assert_eq!(call["decision"], "allow", "{call}");
    scenario.ask_as(
        "builder-scenario",
        "turn-ended",
        json!({"parentSession":"main-agent"}),
    );
    let waiting: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(waiting["returned"], false, "{waiting}");
    for _ in 0..5 {
        scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
        assert!(state().questions.is_empty());
        assert_eq!(state().nudges.get("build"), None);
    }
    scenario.ask_as(
        "judge-scenario",
        "turn-ended",
        json!({"parentSession":"main-agent"}),
    );
    let returned = scenario.done();
    assert_eq!(returned["refusal"]["code"], "judge-dispatch", "{returned}");
    assert!(returned["refusal"]["dispatch"].is_null(), "{returned}");

    let packet = scenario.ask_as("main-agent", "next", json!({}));
    assert!(packet["dispatch"].is_object(), "{packet}");
    let instruction = packet["instruction"].as_str().unwrap();
    assert!(instruction.contains("`dispatch`"), "{packet}");
    assert!(
        instruction.contains("Do not dispatch a builder"),
        "{packet}"
    );
    let call = scenario.ask_as(
        "main-agent",
        "tool-before",
        json!({"parentSession":null,"tool":"task","args":{"prompt":"Pick tests"}}),
    );
    assert_eq!(call["decision"], "allow", "{call}");
    scenario.ask_as(
        "builder-scenario",
        "turn-ended",
        json!({"parentSession":"main-agent"}),
    );
    let waiting: Value =
        serde_json::from_slice(&fs::read(dir.join("dispatch-wait.json")).unwrap()).unwrap();
    assert_eq!(waiting["returned"], false, "{waiting}");
    for _ in 0..5 {
        scenario.ask_as("main-agent", "turn-ended", json!({"harness":"opencode"}));
        assert!(state().questions.is_empty());
        assert_eq!(state().nudges.get("build"), None);
    }
    let tree = git(&scenario.top, &["rev-parse", "HEAD^{tree}"]);
    let plan = json!({"schema":"adlc.related-tests/1", "tree":tree,
        "commands":[{"command":"sh ./selected.sh tests/passing.rs", "reason":"Check the changed behavior", "tests":[{"path":"tests/passing.rs"}]}],
        "uncertainty":"Custom execution is unverified"}).to_string();
    let current = packet_id(&scenario.state());
    let reply = scenario.ask_as("main-agent", "done", json!({"judgeReplies":{current:plan}}));
    assert_eq!(reply["step"], "static-checks", "{reply}");
    assert!(!dir.join("judge-handback.json").exists());
}
