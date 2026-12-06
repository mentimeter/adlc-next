use super::*;
use crate::native_question::HookText;
use adlc_conformance::test_paths::fixture_path;
use serde_json::{Value, json};
use std::path::Path;

struct Saved(String);
impl EnvFile for Saved {
    fn append(&mut self, text: &str) -> std::io::Result<()> {
        self.0.push_str(text);
        Ok(())
    }
}

fn run(event: &str, input: Value, reply: Value) -> (HookOutput, Vec<Value>) {
    let mut sent = Vec::new();
    let output = hook(
        event,
        &input.to_string(),
        &mut |request| {
            sent.push(request.clone());
            reply.clone()
        },
        None,
    );
    (output, sent)
}

fn stdout(output: &HookOutput) -> Value {
    serde_json::from_str(output.stdout.as_deref().unwrap()).unwrap()
}

#[test]
fn input_over_the_cap_is_denied_before_parsing() {
    let big = format!(r#"{{"x":"{}"}}"#, "a".repeat(MAX_HOOK_INPUT));
    let output = hook("pre-tool-use", &big, &mut |_| panic!("judged"), None);
    let out = stdout(&output);
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(
        out["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("1 MiB cap")
    );
    let output = hook("stop", &big, &mut |_| panic!("judged"), None);
    assert_eq!(output.code, 1);
}

#[test]
fn a_write_maps_to_the_guard_and_a_denial_prints_a_deny_decision() {
    let (output, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","hook_event_name":"PreToolUse","tool_name":"Write",
                "tool_input":{"file_path":"src/lib.rs","content":"x"}}),
        json!({"ok":true,"decision":"deny","reason":"Not in this step.","next":"Call next."}),
    );
    assert_eq!(
        sent,
        [
            json!({"op":"tool-before","session":"s-1","parentSession":null,"harness":"claude-code","tool":"write","args":{"filePath":"src/lib.rs","content":"x"},"attended":false,"mode":null})
        ]
    );
    let out = stdout(&output);
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(
        out["hookSpecificOutput"]["permissionDecisionReason"],
        "adlc-next: Not in this step. Next: Call next."
    );
    assert_eq!(output.code, 0);
}

#[test]
fn the_hook_scratchpad_goes_to_the_guard_and_tool_input_cannot_name_one() {
    let call = |extra: Value| {
        let mut input = json!({"session_id":"s-1","hook_event_name":"PreToolUse",
                "tool_name":"Write","tool_input":{"file_path":"/pad/a.md","content":"x",
                "scratchpad_dir":"/elsewhere"}});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        run("pre-tool-use", input, json!({"ok":true,"decision":"allow"})).1
    };
    let sent = call(json!({"scratchpad_dir":"/pad"}));
    assert_eq!(sent[0]["scratchpad"], "/pad");
    // Only Claude Code's own field counts; a tool argument of that name does not.
    for extra in [
        json!({}),
        json!({"scratchpad_dir":""}),
        json!({"scratchpad_dir":7}),
    ] {
        let sent = call(extra);
        assert!(sent[0].get("scratchpad").is_none(), "{}", sent[0]);
    }
}

#[test]
fn an_allowed_call_prints_nothing_so_claude_code_still_asks_for_permission() {
    let (output, _) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"Read","tool_input":{"file_path":"a"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(output, HookOutput::silent());
}

#[test]
fn a_refused_or_broken_guard_reply_denies_the_call() {
    let (output, _) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"ls"}}),
        json!({"ok":false,"refusal":{"code":"state-io","message":"Cannot read the run.",
                "next":"Run adlc-next doctor.","audience":"agent"}}),
    );
    let out = stdout(&output);
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(
        out["hookSpecificOutput"]["permissionDecisionReason"],
        "adlc-next: Cannot read the run. Next: Run adlc-next doctor."
    );
    let (output, _) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"ls"}}),
        json!({"ok":false,"message":"Flat text.","next":"Flat next."}),
    );
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecisionReason"],
        "adlc-next: Flat text. Next: Flat next."
    );
    let (output, sent) = run("pre-tool-use", json!({"tool_name":"Bash"}), json!({}));
    assert!(sent.is_empty());
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    let mut called = false;
    let output = hook(
        "pre-tool-use",
        "not json",
        &mut |_| {
            called = true;
            json!({})
        },
        None,
    );
    assert!(!called);
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn a_subagent_call_is_a_child_of_the_session() {
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Edit",
                "tool_input":{"file_path":"x","old_string":"a","new_string":"b"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["session"], "s-1:a-1");
    assert_eq!(sent[0]["parentSession"], "s-1");
    assert_eq!(sent[0]["tool"], "edit");
}

#[test]
fn tool_names_and_path_keys_map_to_the_guard_shapes() {
    let cases = [
        (
            "Bash",
            json!({"command":"ls"}),
            "bash",
            json!({"command":"ls"}),
        ),
        ("LS", json!({"path":"src"}), "list", json!({"path":"src"})),
        (
            "NotebookEdit",
            json!({"notebook_path":"n.ipynb","new_source":"x"}),
            "edit",
            json!({"filePath":"n.ipynb","new_source":"x"}),
        ),
        (
            "MultiEdit",
            json!({"file_path":"a","edits":[]}),
            "multiedit",
            json!({"filePath":"a","edits":[]}),
        ),
        ("Task", json!({"prompt":"p"}), "task", json!({"prompt":"p"})),
        (
            "Agent",
            json!({"prompt":"p","isolation":"worktree"}),
            "Agent",
            json!({"prompt":"p","isolation":"worktree"}),
        ),
        (
            "Monitor",
            json!({"command":"tail -f a.log","description":"d","timeout_ms":1000}),
            "bash",
            json!({"command":"tail -f a.log","description":"d","timeout_ms":1000}),
        ),
        (
            "Monitor",
            json!({"ws":{"url":"wss://example.test/s"},"description":"d","timeout_ms":1000}),
            "Monitor",
            json!({"ws":{"url":"wss://example.test/s"},"description":"d","timeout_ms":1000}),
        ),
        (
            "Monitor",
            json!({"command":"ls","ws":{"url":"wss://example.test/s"},"description":"d"}),
            "Monitor",
            json!({"command":"ls","ws":{"url":"wss://example.test/s"},"description":"d"}),
        ),
        (
            "mcp__x__write_file",
            json!({"path":"a"}),
            "mcp__x__write_file",
            json!({"path":"a"}),
        ),
    ];
    for (tool, input, name, args) in cases {
        assert_eq!(tool_call(tool, &input), (name.to_string(), args), "{tool}");
    }
}

fn pre_tool_use_with(tool: &str, input: Value, cwd: Option<Value>) -> (HookOutput, Vec<Value>) {
    let mut hook = json!({"session_id":"s-1","tool_name":tool,"tool_input":input});
    if let Some(cwd) = cwd {
        hook["cwd"] = cwd;
    }
    run("pre-tool-use", hook, json!({"ok":true,"decision":"allow"}))
}

#[test]
fn the_hook_cwd_is_the_bash_workdir_and_the_start_of_relative_paths() {
    let (_, sent) = pre_tool_use_with(
        "Bash",
        json!({"command":"rm fee_test.rs"}),
        Some(json!("/work/repo/tests")),
    );
    assert_eq!(
        sent[0]["args"],
        json!({"command":"rm fee_test.rs","workdir":"/work/repo/tests"})
    );
    for (tool, input, key) in [
        (
            "Write",
            json!({"file_path":"fee_test.rs","content":"x"}),
            "filePath",
        ),
        (
            "Edit",
            json!({"file_path":"fee_test.rs","old_string":"a","new_string":"b"}),
            "filePath",
        ),
        ("Read", json!({"file_path":"fee_test.rs"}), "filePath"),
        (
            "NotebookEdit",
            json!({"notebook_path":"fee_test.rs","new_source":"x"}),
            "filePath",
        ),
        (
            "Grep",
            json!({"pattern":"fee","path":"fee_test.rs"}),
            "path",
        ),
    ] {
        let (_, sent) = pre_tool_use_with(tool, input, Some(json!("/work/repo/tests/")));
        assert_eq!(
            sent[0]["args"][key], "/work/repo/tests/fee_test.rs",
            "{tool}"
        );
    }
    let (_, sent) = pre_tool_use_with(
        "Write",
        json!({"file_path":"/work/repo/src/lib.rs","content":"x"}),
        Some(json!("/work/repo/tests")),
    );
    assert_eq!(sent[0]["args"]["filePath"], "/work/repo/src/lib.rs");
    // A tool without a mapping keeps its arguments.
    let (_, sent) = pre_tool_use_with(
        "mcp__x__write_file",
        json!({"path":"a"}),
        Some(json!("/work/repo/tests")),
    );
    assert_eq!(sent[0]["args"], json!({"path":"a"}));
    // An agent verb stays the agent tool.
    let (_, sent) = pre_tool_use_with(
        "Bash",
        json!({"command":"adlc-next next"}),
        Some(json!("/work/repo/tests")),
    );
    assert_eq!(sent[0]["tool"], "adlc_next");
}

#[test]
fn a_hook_without_cwd_keeps_paths_from_the_repository_root() {
    let (_, sent) = pre_tool_use_with("Bash", json!({"command":"rm fee_test.rs"}), None);
    assert_eq!(sent[0]["args"], json!({"command":"rm fee_test.rs"}));
    let (_, sent) = pre_tool_use_with("Write", json!({"file_path":"a.rs","content":"x"}), None);
    assert_eq!(sent[0]["args"]["filePath"], "a.rs");
}

#[test]
fn a_cwd_that_is_not_an_absolute_folder_or_a_second_workdir_denies_the_call() {
    for cwd in [json!(7), json!(null), json!({}), json!(""), json!("tests")] {
        for tool in ["Bash", "Read"] {
            let (output, sent) = pre_tool_use_with(
                tool,
                json!({"command":"ls","file_path":"README.md"}),
                Some(cwd.clone()),
            );
            assert!(sent.is_empty(), "{tool} {cwd}");
            let out = stdout(&output);
            assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
            assert!(
                out["hookSpecificOutput"]["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .contains("`cwd`"),
                "{out}"
            );
        }
    }
    let (output, sent) = pre_tool_use_with(
        "Bash",
        json!({"command":"ls","workdir":"/work/repo"}),
        Some(json!("/work/repo/tests")),
    );
    assert!(sent.is_empty());
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    let (_, sent) = pre_tool_use_with(
        "Bash",
        json!({"command":"ls","workdir":"/work/repo/tests"}),
        Some(json!("/work/repo/tests")),
    );
    assert_eq!(sent[0]["args"]["workdir"], "/work/repo/tests");
}

#[test]
fn the_cwd_vectors_hold_without_the_binary() {
    let vectors = [
        include_str!("../../../../conformance/vectors/adapter/claude-code-cwd.jsonl"),
        include_str!("../../../../conformance/vectors/adapter/claude-code-tools.jsonl"),
    ]
    .concat();
    let mut input = String::new();
    let mut expected = Vec::new();
    for line in vectors.lines().filter(|line| !line.trim().is_empty()) {
        let mut case: Value = serde_json::from_str(line).unwrap();
        expected.push((case["id"].clone(), case["expect"]["decision"].clone()));
        case.as_object_mut().unwrap().remove("expect");
        input.push_str(&format!("{case}\n"));
    }
    let mut output = Vec::new();
    crate::conformance::run("tool-before", input.as_bytes(), &mut output).unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), expected.len());
    for ((id, decision), reply) in expected.iter().zip(&replies) {
        assert_eq!(&reply["id"], id);
        assert_eq!(&reply["decision"], decision, "{reply}");
    }
}

#[test]
fn a_nudge_blocks_the_stop_and_silence_lets_it_end() {
    let (output, sent) = run(
        "stop",
        json!({"session_id":"s-1","hook_event_name":"Stop","stop_hook_active":false}),
        json!({"ok":true,"nudge":"Call done."}),
    );
    assert_eq!(
        sent,
        [json!({"op":"turn-ended","session":"s-1","harness":"claude-code","attended":false})]
    );
    assert_eq!(
        stdout(&output),
        json!({"decision":"block","reason":"Call done."})
    );
    let (_, sent) = run(
        "stop",
        json!({"session_id":"s-1","hook_event_name":"Stop","stop_hook_active":true,"permission_mode":"default"}),
        json!({"ok":true,"nudge":"Call done."}),
    );
    assert_eq!(
        sent,
        [
            json!({"op":"turn-ended","session":"s-1","harness":"claude-code","attended":true,"stopHookActive":true})
        ]
    );
    let (output, _) = run(
        "stop",
        json!({"session_id":"s-1"}),
        json!({"ok":true,"nudge":null}),
    );
    assert_eq!(output, HookOutput::silent());
    let (output, sent) = run(
        "stop",
        json!({"session_id":"s-1","agent_id":"a-1"}),
        json!({"ok":true,"nudge":"Call done."}),
    );
    assert!(sent.is_empty());
    assert_eq!(output, HookOutput::silent());
}

#[test]
fn only_a_mode_that_waits_for_a_person_marks_the_prompt_and_the_stop_attended() {
    for mode in ATTENDED_MODES {
        assert!(attended(&json!({"permission_mode": mode})), "{mode}");
    }
    // Fail closed: a mode that can run with nobody there, an unknown or missing mode,
    // or a non-text one.
    for input in [
        json!({"permission_mode":"auto"}),
        json!({"permission_mode":"bypassPermissions"}),
        json!({"permission_mode":"dontAsk"}),
        json!({"permission_mode":"Default"}),
        json!({"permission_mode":""}),
        json!({"permission_mode":true}),
        json!({}),
    ] {
        assert!(!attended(&input), "{input}");
    }
    let (_, sent) = run(
        "stop",
        json!({"session_id":"s-1","hook_event_name":"Stop","permission_mode":"auto"}),
        json!({"ok":true,"nudge":null}),
    );
    assert_eq!(sent[0]["attended"], false);
    let input = json!({"session_id":"s-1","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion",
        "permission_mode":"acceptEdits",
        "tool_input":{"questions":[]},"tool_response":{"questions":[],"answers":{}}});
    let mut seen = Vec::new();
    hook_with_learnings(
        "post-tool-use",
        &input.to_string(),
        &mut |_| panic!("no core op"),
        &mut |_, completed| {
            seen.push(completed.clone());
            None
        },
        None,
        &mut || None,
    );
    assert_eq!(seen[0]["attended"], true);
    assert_eq!(seen[0]["mode"], "acceptEdits");
}

#[test]
fn the_post_tool_use_hook_gives_only_a_completed_prompt_to_the_core() {
    let input = json!({"session_id":"s-1","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion",
            "tool_input":{"questions":[]},"tool_response":{"questions":[],"answers":{}}});
    let mut seen = Vec::new();
    let output = hook_with_learnings(
        "post-tool-use",
        &input.to_string(),
        &mut |_| panic!("no core op"),
        &mut |session, hook_input| {
            seen.push((session.to_string(), hook_input.clone()));
            Some(HookText::agent("Recorded."))
        },
        None,
        &mut || None,
    );
    assert_eq!(
        seen,
        [(
            "s-1".to_string(),
            json!({"tool":"AskUserQuestion","id":null,"questions":[],"shown":[],"answers":{},"attended":false,"mode":null})
        )]
    );
    assert_eq!(
        stdout(&output),
        json!({"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"Recorded."}})
    );
    // Another tool, or a prompt that no open run owns, passes in silence.
    let mut other = input.clone();
    other["tool_name"] = json!("Bash");
    let output = hook_with_learnings(
        "post-tool-use",
        &other.to_string(),
        &mut |_| panic!("no core op"),
        &mut |_, _| panic!("not a prompt"),
        None,
        &mut || None,
    );
    assert_eq!(output, HookOutput::silent());
    let output = hook(
        "post-tool-use",
        &input.to_string(),
        &mut |_| panic!("no core op"),
        None,
    );
    assert_eq!(output, HookOutput::silent());
    // A wrong event name is a notice, never a submission.
    let mut wrong = input.clone();
    wrong["hook_event_name"] = json!("PreToolUse");
    let output = hook_with_learnings(
        "post-tool-use",
        &wrong.to_string(),
        &mut |_| panic!("no core op"),
        &mut |_, _| panic!("not a prompt"),
        None,
        &mut || None,
    );
    assert_eq!(output.code, 1);
}

#[test]
fn a_prompt_that_acted_on_nothing_tells_the_person_and_the_agent() {
    let input = json!({"session_id":"s-1","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion",
            "tool_use_id":"call-1","tool_input":{"questions":[]},"tool_response":{"questions":[],"answers":{}}});
    let post = |text: HookText| {
        hook_with_learnings(
            "post-tool-use",
            &input.to_string(),
            &mut |_| panic!("no core op"),
            &mut |_, _| Some(text.clone()),
            None,
            &mut || None,
        )
    };
    let output = post(HookText {
        agent: Some("Ask again now.".into()),
        person: Some("adlc-next: your answer did nothing.".into()),
    });
    assert_eq!(output.code, 0);
    assert_eq!(
        stdout(&output),
        json!({"systemMessage":"adlc-next: your answer did nothing.",
                "hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"Ask again now."}})
    );
    // A text for the person alone still reaches the person.
    let output = post(HookText::person("adlc-next: your answer did nothing."));
    assert_eq!(
        stdout(&output),
        json!({"systemMessage":"adlc-next: your answer did nothing."})
    );
    assert_eq!(post(HookText::default()), HookOutput::silent());
}

#[test]
fn an_allowed_question_call_shows_the_core_message_and_a_denied_one_records_nothing() {
    let input = json!({"session_id":"s-1","hook_event_name":"PreToolUse","tool_name":"AskUserQuestion",
            "tool_use_id":"call-1","tool_input":{"questions":[]}});
    let mut seen = Vec::new();
    let output = hook_with_learnings(
        "pre-tool-use",
        &input.to_string(),
        &mut |_| json!({"ok":true,"decision":"allow"}),
        &mut |_, completed| {
            seen.push(completed.clone());
            Some(HookText::person("adlc-next: the plan."))
        },
        None,
        &mut || None,
    );
    assert_eq!(
        seen,
        [json!({"phase":"allowed","tool":"AskUserQuestion","id":"call-1","questions":[]})]
    );
    assert_eq!(
        stdout(&output),
        json!({"systemMessage":"adlc-next: the plan."})
    );
    // Nothing to show: the allow stays silent.
    let output = hook_with_learnings(
        "pre-tool-use",
        &input.to_string(),
        &mut |_| json!({"ok":true,"decision":"allow"}),
        &mut |_, _| None,
        None,
        &mut || None,
    );
    assert_eq!(output, HookOutput::silent());
    // A denied call never reaches the record.
    let output = hook_with_learnings(
        "pre-tool-use",
        &input.to_string(),
        &mut |_| json!({"ok":true,"decision":"deny","reason":"No.","next":"Stop."}),
        &mut |_, _| panic!("a denied call records nothing"),
        None,
        &mut || None,
    );
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn an_ask_user_question_call_with_answers_is_denied() {
    let call = |tool_input: Value| {
        guard_call(
            &json!({"session_id":"s-1","tool_name":"AskUserQuestion","tool_input":tool_input}),
        )
    };
    let questions = json!([{"question":"Which?","header":"D1","options":[{"label":"a","description":"Option 1"},{"label":"b","description":"Option 2"}],"multiSelect":false}]);
    assert_eq!(call(json!({"questions": questions})).unwrap().0, "question");
    for answers in [json!({"Which?":"a"}), json!({}), Value::Null] {
        let (reason, next) = call(json!({"questions": questions, "answers": answers})).unwrap_err();
        assert!(reason.contains("cannot carry answers"), "{reason}");
        assert!(next.contains("without the answers field"), "{next}");
    }
}

#[test]
fn doctor_accepts_the_ask_user_question_matcher_only_for_post_tool_use() {
    let command = format!("node {} post-tool-use", hook_file());
    let narrow = |matcher: &str| {
        with_hook(
            "PostToolUse",
            json!({"matcher":matcher,"hooks":[{"type":"command","command":command}]}),
        )
    };
    assert!(
        doctor_for(&narrow("AskUserQuestion"))
            .unwrap()
            .starts_with("claude-code-hooks: ok")
    );
    assert!(
        doctor_for(&narrow("*"))
            .unwrap()
            .starts_with("claude-code-hooks: ok")
    );
    let line = doctor_for(&narrow("Bash")).unwrap();
    assert!(
        line.starts_with("claude-code-hooks: not active: PostToolUse: matcher"),
        "{line}"
    );
    let pre = with_hook(
        "PreToolUse",
        json!({"matcher":"AskUserQuestion","hooks":[{"type":"command","command":format!("node {} pre-tool-use", hook_file())}]}),
    );
    let line = doctor_for(&pre).unwrap();
    assert!(
        line.starts_with("claude-code-hooks: not active: PreToolUse: matcher"),
        "{line}"
    );
}

#[test]
fn a_refused_stop_shows_the_core_refusal() {
    let (output, _) = run(
        "stop",
        json!({"session_id":"s-1"}),
        json!({"ok":false,"refusal":{"code":"state-io","message":"Cannot read the run.",
                "next":"Run adlc-next doctor.","audience":"agent"}}),
    );
    assert_eq!(output.code, 1);
    assert_eq!(
        output.stderr.as_deref(),
        Some("adlc-next: Cannot read the run. Run adlc-next doctor.")
    );
}

#[test]
fn session_start_saves_the_session_and_model_for_the_command_line() {
    let mut saved = Saved(String::new());
    let output = hook(
            "session-start",
            &json!({"session_id":"it's","hook_event_name":"SessionStart","source":"startup","model":"synthetic-model"}).to_string(),
            &mut |_| panic!("session-start sends no request"),
            Some(&mut saved),
        );
    assert_eq!(
        saved.0,
        "export ADLC_NEXT_HARNESS=claude-code\nexport ADLC_NEXT_SESSION='it'\\''s'\nexport ADLC_NEXT_HARNESS_MODEL='synthetic-model'\n"
    );
    let context = stdout(&output)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(context.contains("`adlc-next next`"), "{context}");
    let output = hook(
        "session-start",
        &json!({"session_id":"s-2"}).to_string(),
        &mut |_| json!({}),
        None,
    );
    let context = stdout(&output)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(context.contains("--session 's-2'"), "{context}");
}

#[test]
fn an_unknown_event_or_a_mismatched_event_name_is_an_error() {
    let output = hook("post-tool-use", "{}", &mut |_| json!({}), None);
    assert_eq!(output.code, 1);
    assert!(output.stdout.is_none());
    let (output, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s","hook_event_name":"PostToolUse","tool_name":"Write"}),
        json!({}),
    );
    assert!(sent.is_empty());
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn a_subagent_stop_sent_to_the_stop_hook_is_a_notice_and_sends_nothing() {
    let (output, sent) = run(
        "stop",
        json!({"session_id":"s-1","agent_id":"a-1","hook_event_name":"SubagentStop"}),
        json!({"ok":true,"nudge":"Call done."}),
    );
    assert!(sent.is_empty());
    assert_eq!(output.code, 1);
    assert!(output.stdout.is_none());
    let notice = output.stderr.unwrap();
    assert!(notice.contains("SubagentStop"), "{notice}");
}

#[test]
fn the_verb_table_lists_every_hook_event() {
    let verb = crate::verbs::find("hook").unwrap();
    let names: Vec<_> = EVENTS.iter().map(|(name, _)| *name).collect();
    assert!(
        matches!(verb.args, [crate::verbs::Values::Fixed(listed)] if *listed == names.as_slice())
    );
}

#[test]
fn the_command_line_reads_the_harness_from_the_environment() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    };
    assert_eq!(cli_harness(env(&[])), Ok(None));
    assert_eq!(
        cli_harness(env(&[
            (HARNESS_ENV, "claude-code"),
            (SESSION_ENV, "s-1"),
            (MODEL_ENV, " ")
        ])),
        Ok(Some(CliHarness {
            session: Some("s-1".into()),
            model: None,
            project: None,
        }))
    );
    assert!(cli_harness(env(&[(HARNESS_ENV, "other")])).is_err());
    let caps = capabilities();
    assert_eq!(caps["modelPerDispatch"], false);
    assert_eq!(
        caps.as_object().unwrap().len(),
        crate::engine::adapter::CAPABILITIES.len()
    );
    assert_eq!(harness_report(Some("m"))["sessionModel"], "m");
    assert!(harness_report(None).get("sessionModel").is_none());
}

/// A synthetic path that is absolute on this platform. See [`fixture_path`].
fn synthetic(unix: &str) -> String {
    fixture_path(unix)
}

fn hook_file() -> String {
    synthetic("/synthetic/home/.claude/adlc-next/hook.mjs")
}

fn synthetic_var(name: &str) -> Option<String> {
    (name == "HOME").then(|| synthetic("/synthetic/home"))
}

fn doctor_for(settings: &str) -> Option<String> {
    let path = std::path::PathBuf::from(synthetic("/synthetic/.claude/settings.json"));
    // Doctor also checks that a node path in a hook command exists.
    doctor_line(&[(path, Some(settings.into()))], &synthetic_var, &|file| {
        file == Path::new(&hook_file()) || file == Path::new("/usr/bin/node")
    })
}

#[test]
fn doctor_reports_a_hook_whose_node_is_not_on_path() {
    let settings = include_str!("../../../../adapters/claude-code/settings.json");
    let path = std::path::PathBuf::from(synthetic("/synthetic/.claude/settings.json"));
    let var = |name: &str| match name {
        "HOME" => Some(synthetic("/synthetic/home")),
        "PATH" => Some(synthetic("/synthetic/bin")),
        _ => None,
    };
    let without = doctor_line(&[(path.clone(), Some(settings.into()))], &var, &|file| {
        file == Path::new(&hook_file())
    })
    .unwrap();
    assert!(
        without.starts_with("claude-code-hooks: not active: ")
            && without.contains("no PATH folder holds node"),
        "{without}"
    );
    let node = Path::new(&synthetic("/synthetic/bin")).join(if cfg!(windows) {
        "node.exe"
    } else {
        "node"
    });
    let with = doctor_line(&[(path, Some(settings.into()))], &var, &|file| {
        file == Path::new(&hook_file()) || file == node
    })
    .unwrap();
    assert!(with.starts_with("claude-code-hooks: ok ("), "{with}");
}

fn with_hook(claude_event: &str, group: Value) -> String {
    let mut settings: Value = serde_json::from_str(include_str!(
        "../../../../adapters/claude-code/settings.json"
    ))
    .unwrap();
    settings["hooks"][claude_event] = json!([group]);
    settings.to_string()
}

#[test]
fn a_cloud_session_needs_claude_code_and_the_remote_flag() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    };
    assert!(cloud_session(&env(&[
        ("CLAUDECODE", "1"),
        ("CLAUDE_CODE_REMOTE", "true")
    ])));
    assert!(cloud_session(&env(&[
        ("CLAUDECODE", "1"),
        ("CLAUDE_CODE_REMOTE", "1")
    ])));
    for pairs in [
        &[("CLAUDECODE", "1")][..],
        &[("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "false")][..],
        &[("CLAUDECODE", "0"), ("CLAUDE_CODE_REMOTE", "true")][..],
        &[("CLAUDE_CODE_REMOTE", "true")][..],
    ] {
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        };
        assert!(!cloud_session(&get), "{pairs:?}");
    }
}

#[test]
fn the_claude_code_adapter_gives_no_chat_approval() {
    // The owner approves in a terminal or with approve --remote, so a cloud session
    // without grant keys has no route (contract §7.1).
    assert!(!chat_approval());
}

#[test]
fn doctor_says_a_cloud_session_does_not_load_the_user_mcp_server() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    };
    let user = Path::new("/home/a/.claude.json");
    let project = Path::new("/repo/.mcp.json");
    let entry = include_str!("../../../../adapters/claude-code/mcp.json");
    let other = r#"{"mcpServers":{"mine":{"command":"mine"}}}"#;
    let local = env(&[("CLAUDECODE", "1")]);
    let cloud = env(&[("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "true")]);
    let outside = env(&[]);

    let line = mcp_line(&local, (user, Some(entry)), None).unwrap();
    assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");
    let line = mcp_line(&outside, (user, Some(entry)), None).unwrap();
    assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");

    // The server is only in the user's config file. A cloud session does not always load it,
    // and can give the tool as a deferred tool, so the line says how to load it and never
    // says that the agent has no tool.
    let line = mcp_line(&cloud, (user, Some(entry)), Some((project, None))).unwrap();
    assert_eq!(
        line,
        "claude-code-mcp: unsure: this is a Claude Code cloud session, and the `adlc-next` server is only in /home/a/.claude.json, which a cloud session does not always load when it starts. A cloud session can still give the agent the adlc_next tool, often as a deferred tool. To load it, the agent calls ToolSearch with query `select:mcp__adlc-next__adlc_next`. When ToolSearch finds no such tool, the agent runs the agent verbs in the shell. To load the server in every cloud session: a person runs adlc-next enable --only claude-code --project in the repository, which adds the adlc-next entry of adapters/claude-code/mcp.json under mcpServers in .mcp.json at the repository root, commits .mcp.json, and starts a new session; until then the agent runs the agent verbs in the shell. See adapters/claude-code/README.md, section Cloud sessions"
    );
    assert!(!line.contains("gets no"), "{line}");
    assert!(line.contains("a person runs adlc-next enable --only claude-code --project in the repository, which adds the adlc-next entry of adapters/claude-code/mcp.json under mcpServers in .mcp.json at the repository root, commits .mcp.json"), "{line}");

    // The repository's .mcp.json is loaded everywhere, so it counts first.
    for get in [&local as &dyn Fn(&str) -> Option<String>, &cloud, &outside] {
        let line = mcp_line(get, (user, None), Some((project, Some(entry)))).unwrap();
        assert_eq!(line, "claude-code-mcp: ok (/repo/.mcp.json)");
    }

    let line = mcp_line(&cloud, (user, Some(other)), Some((project, Some(other)))).unwrap();
    assert!(line.starts_with("claude-code-mcp: missing: no MCP server `adlc-next` in .mcp.json at the repository root or in /home/a/.claude.json. A cloud session can still give the agent the adlc_next tool, often as a deferred tool. To load it, the agent calls ToolSearch with query `select:mcp__adlc-next__adlc_next`."), "{line}");
    assert!(!line.contains("gets no"), "{line}");
    let line = mcp_line(&local, (user, None), Some((project, Some("not json")))).unwrap();
    assert!(
        line.starts_with(
            "claude-code-mcp: missing: no MCP server `adlc-next` in /home/a/.claude.json"
        ),
        "{line}"
    );
    assert!(line.contains("a person runs adlc-next enable"), "{line}");
    assert_eq!(mcp_line(&outside, (user, Some(other)), None), None);

    // Only a cloud session's own shell says so; a value other than true is not a cloud session.
    let not_cloud = env(&[("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "false")]);
    let line = mcp_line(&not_cloud, (user, Some(entry)), None).unwrap();
    assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");
    let setup_script = env(&[("CLAUDE_CODE_REMOTE", "true")]);
    let line = mcp_line(&setup_script, (user, Some(entry)), None).unwrap();
    assert_eq!(line, "claude-code-mcp: ok (/home/a/.claude.json)");
}

#[test]
fn doctor_names_missing_claude_code_hooks_only_when_adlc_next_is_configured() {
    let path = std::path::PathBuf::from(synthetic("/synthetic/.claude/settings.json"));
    let any = |_: &Path| true;
    let not_installed = |line: Option<String>| {
        let line = line.unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not installed."),
            "{line}"
        );
        assert!(line.contains("a person runs adlc-next enable"), "{line}");
    };
    not_installed(doctor_line(&[(path.clone(), None)], &synthetic_var, &any));
    not_installed(doctor_for("{\"hooks\":{}}"));
    not_installed(doctor_line(&[], &synthetic_var, &any));
    let full = include_str!("../../../../adapters/claude-code/settings.json");
    assert_eq!(
        doctor_for(full),
        Some(format!(
            "claude-code-hooks: ok ({})",
            synthetic("/synthetic/.claude/settings.json")
        ))
    );
    let partial = json!({"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]}]}});
    let line = doctor_for(&partial.to_string()).unwrap();
    assert!(
        line.starts_with("claude-code-hooks: missing: SessionStart, PostToolUse, Stop in "),
        "{line}"
    );
}

#[test]
fn doctor_reports_disabled_hooks_at_any_level_as_not_active() {
    let user = std::path::PathBuf::from(synthetic("/synthetic/home/.claude/settings.json"));
    let local = std::path::PathBuf::from(synthetic("/synthetic/repo/.claude/settings.local.json"));
    let full = include_str!("../../../../adapters/claude-code/settings.json");
    let files = [
        (user, Some(full.to_string())),
        (local, Some("{\"disableAllHooks\": true}".to_string())),
    ];
    let line = doctor_line(&files, &synthetic_var, &|_| true).unwrap();
    assert!(
        line.starts_with(&format!(
            "claude-code-hooks: not active: disableAllHooks is true in {}",
            synthetic("/synthetic/repo/.claude/settings.local.json")
        )),
        "{line}"
    );
    let off = json!({"disableAllHooks": false}).to_string();
    let files = [
        (files[0].0.clone(), files[0].1.clone()),
        (files[1].0.clone(), Some(off)),
    ];
    let line = doctor_line(&files, &synthetic_var, &|_| true).unwrap();
    assert!(line.starts_with("claude-code-hooks: ok ("), "{line}");
}

#[test]
fn doctor_reports_a_narrow_matcher_as_not_active() {
    let command = "node \"$HOME/.claude/adlc-next/hook.mjs\" pre-tool-use";
    for matcher in [json!("Read"), json!("Bash|Write"), json!(1)] {
        let settings = with_hook(
            "PreToolUse",
            json!({"matcher": matcher, "hooks":[{"type":"command","command":command}]}),
        );
        let line = doctor_for(&settings).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: matcher "),
            "{line}"
        );
    }
    for matcher in [json!("*"), json!("")] {
        let settings = with_hook(
            "PreToolUse",
            json!({"matcher": matcher, "hooks":[{"type":"command","command":command}]}),
        );
        assert!(
            doctor_for(&settings)
                .unwrap()
                .starts_with("claude-code-hooks: ok (")
        );
    }
    let settings = with_hook(
        "Stop",
        json!({"matcher":"never", "hooks":[{"type":"command","command":"adlc-next hook stop"}]}),
    );
    let line = doctor_for(&settings).unwrap();
    assert!(
        line.starts_with("claude-code-hooks: not active: Stop: matcher \"never\""),
        "{line}"
    );
}

#[test]
fn doctor_reports_a_command_that_only_mentions_adlc_next_as_not_active() {
    for command in [
        "true # adlc-next hook pre-tool-use",
        "echo adlc-next hook pre-tool-use",
        "echo 'adlc-next hook pre-tool-use'",
        "adlc-next hook pre-tool-use || true",
        "adlc-next hook pre-tool-use; exit 0",
        "adlc-next hook stop",
        "adlc-next hook pre-tool-use extra",
        "node /synthetic/adlc-next/other.mjs pre-tool-use",
        "node \"$HOME/.claude/adlc-next/hook.mjs\" pre-tool-use $(true)",
        "node \"$UNSET_SYNTHETIC/adlc-next/hook.mjs\" pre-tool-use",
    ] {
        let settings = with_hook(
            "PreToolUse",
            json!({"matcher":"*","hooks":[{"type":"command","command":command}]}),
        );
        let line = doctor_for(&settings).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: "),
            "{command}: {line}"
        );
    }
    let settings = with_hook(
        "PreToolUse",
        json!({"matcher":"*","hooks":[{"type":"prompt","command":"adlc-next hook pre-tool-use"}]}),
    );
    assert!(
        doctor_for(&settings)
            .unwrap()
            .starts_with("claude-code-hooks: not active: PreToolUse: ")
    );
    for command in [
        "adlc-next hook pre-tool-use",
        "'adlc-next' hook pre-tool-use",
        "node ~/.claude/adlc-next/hook.mjs pre-tool-use",
        "node ${HOME}/.claude/adlc-next/hook.mjs pre-tool-use",
        &format!("/usr/bin/node '{}' pre-tool-use", hook_file()),
    ] {
        let settings = with_hook(
            "PreToolUse",
            json!({"matcher":"*","hooks":[{"type":"command","command":command}]}),
        );
        let line = doctor_for(&settings).unwrap();
        assert!(
            line.starts_with("claude-code-hooks: ok ("),
            "{command}: {line}"
        );
    }
}

#[test]
fn doctor_reports_a_missing_hook_file_as_not_active() {
    let full = include_str!("../../../../adapters/claude-code/settings.json");
    let path = std::path::PathBuf::from(synthetic("/synthetic/.claude/settings.json"));
    let line = doctor_line(&[(path, Some(full.into()))], &synthetic_var, &|_| false).unwrap();
    assert!(
        line.starts_with(&format!(
            "claude-code-hooks: not active: SessionStart: the hook file {} does not exist",
            hook_file()
        )),
        "{line}"
    );
    assert!(line.contains("; PreToolUse: the hook file "), "{line}");
    assert!(line.contains("; Stop: the hook file "), "{line}");
    let relative = with_hook(
        "PreToolUse",
        json!({"matcher":"*","hooks":[{"type":"command","command":"node adlc-next/hook.mjs pre-tool-use"}]}),
    );
    let line = doctor_for(&relative).unwrap();
    assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: the hook file adlc-next/hook.mjs is not an absolute path"),
            "{line}"
        );
    let binary = with_hook(
        "PreToolUse",
        json!({"matcher":"*","hooks":[{"type":"command","command":"/synthetic/bin/adlc-next hook pre-tool-use"}]}),
    );
    let line = doctor_for(&binary).unwrap();
    assert!(
            line.starts_with("claude-code-hooks: not active: PreToolUse: the binary /synthetic/bin/adlc-next does not exist"),
            "{line}"
        );
}

#[test]
fn one_working_hook_is_enough_and_the_missing_events_are_named_with_broken_ones() {
    let settings = json!({"hooks":{
        "PreToolUse":[
            {"matcher":"Read","hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]},
            {"hooks":[{"type":"command","command":"adlc-next hook pre-tool-use"}]}
        ],
        "Stop":[{"hooks":[{"type":"command","command":"echo adlc-next hook stop"}]}]
    }});
    let line = doctor_for(&settings.to_string()).unwrap();
    assert!(
        line.starts_with(
            "claude-code-hooks: not active: Stop: command `echo adlc-next hook stop` is not "
        ),
        "{line}"
    );
    assert!(
        line.contains(
            "; SessionStart: no hook runs adlc-next; PostToolUse: no hook runs adlc-next in "
        ),
        "{line}"
    );
    assert!(!line.contains("PreToolUse"), "{line}");
}

#[test]
fn settings_files_include_the_managed_level() {
    let files = settings_files(
        |name| (name == "HOME").then(|| "/synthetic/home".to_string()),
        Some(Path::new("/synthetic/repo")),
    );
    assert_eq!(files.len(), 4);
    assert_eq!(files[3], managed_settings_file());
    assert!(files[3].ends_with("managed-settings.json"));
}

#[test]
fn only_a_plain_agent_verb_command_is_the_agent_tool() {
    for (command, verb) in [
        ("adlc-next next", Some("next")),
        ("adlc-next done", Some("done")),
        ("adlc-next --session s-1 done", Some("done")),
        ("adlc-next --run T-1 status --json", Some("status")),
        (
            "adlc-next start 'Fix it; then $HOME & `x` > y'",
            Some("start"),
        ),
        (
            "adlc-next answer D1 'Keep the old behavior'",
            Some("answer"),
        ),
        ("adlc-next --session other done", None),
        ("adlc-next stop", None),
        ("adlc-next approve", None),
        ("adlc-next dashboard --once", None),
        ("adlc-next next > notes.txt", None),
        ("adlc-next next; rm -rf src", None),
        ("adlc-next next && touch x", None),
        ("adlc-next answer D1 \"$TEXT\"", None),
        ("adlc-next answer D1 $(cat x)", None),
        ("adlc-next start 'open", None),
        ("ADLC_NEXT_EVAL=x adlc-next next", None),
        ("env adlc-next next", None),
        ("./adlc-next next", None),
        ("/usr/local/bin/adlc-next next", None),
        ("adlc-next next <<< x", None),
        ("adlc-next --verbose next", None),
        ("adlc-next next | tee x", None),
        ("adlc-next next\ntouch x", None),
        ("adlc-next next # note", None),
        ("adlc-next answer D1 it\\'s", None),
        ("adlc-next", None),
    ] {
        assert_eq!(agent_verb(command, "s-1", false), verb, "{command}");
    }
}

#[test]
fn a_subagent_agent_verb_must_name_its_own_child_session() {
    for (command, verb) in [
        ("adlc-next --session s-1:a-1 done", Some("done")),
        (
            "adlc-next --run T-1 --session s-1:a-1 status",
            Some("status"),
        ),
        ("adlc-next done", None),
        ("adlc-next --run T-1 next", None),
        ("adlc-next --session s-1 done", None),
        ("adlc-next --session s-1:a-1 --session s-1 done", None),
        ("adlc-next --session s-1:a-2 done", None),
    ] {
        assert_eq!(agent_verb(command, "s-1:a-1", true), verb, "{command}");
    }
}

#[test]
fn a_subagent_verb_as_the_parent_is_denied_and_as_the_child_reaches_the_guard() {
    for command in ["adlc-next done", "adlc-next --session s-1 done"] {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{command}");
        let out = stdout(&output);
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(
            out["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .contains("Run `adlc-next --session 's-1:a-1' done` instead."),
            "{out}"
        );
    }
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":"adlc-next --session s-1:a-1 done"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "adlc_next");
    assert_eq!(sent[0]["session"], "s-1:a-1");
    assert_eq!(sent[0]["parentSession"], "s-1");
    // Any other shell form that runs an agent verb would run it as the parent.
    for command in [
        "adlc-next done 2>&1",
        "adlc-next done | cat",
        "adlc-next --session s-1:a-1 done; true",
        "ADLC_NEXT_SESSION=s-1 adlc-next done",
        "/usr/local/bin/adlc-next status",
        "\"adlc-next\" next",
        "cargo run -q --bin adlc-next -- done",
        "sh -c 'adlc-next answer D1 yes'",
    ] {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{command}");
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny",
            "{command}"
        );
    }
    // A command the guard cannot read says so, and does not blame the session flag.
    for command in [
        "adlc-next --session s-1:a-1 done --frozen-test-wrong \"tests/a.rs: total (12) is wrong\"",
        "adlc-next --session s-1:a-1 done 2>&1",
    ] {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{command}");
        let out = stdout(&output);
        let reason = out["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(
            reason.contains("could not read this adlc-next command"),
            "{command}: {out}"
        );
        assert!(!reason.contains("as its own session"), "{command}: {out}");
        assert!(
            reason.contains("Run `adlc-next --session 's-1:a-1' done …` alone"),
            "{command}: {out}"
        );
    }
    // The same report in single quotes reaches the guard as the child session.
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":"adlc-next --session s-1:a-1 done --frozen-test-wrong 'tests/a.rs: total (12) is wrong'"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "adlc_next");
    assert_eq!(sent[0]["session"], "s-1:a-1");
    // Commands that name no agent verb, or no adlc-next program, keep the shell guard.
    for command in [
        "cargo build --bin adlc-next",
        "git status",
        "adlc-next --version",
    ] {
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":command}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(sent[0]["tool"], "bash", "{command}");
    }
    // The main session keeps today's shell forms.
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done > x"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "bash");
}

#[test]
fn a_search_that_names_the_program_word_names_no_verb() {
    for command in [
        "grep -rn 'premortem\\|build_steps' /src/adlc-next/crates | head",
        "grep -n 'fn done' /src/adlc-next/crates/adlc-core/src/engine.rs",
        "grep -rln status /home/user/adlc-next/docs | head -5 | wc -l",
        "egrep -n 'next|start' /src/adlc-next/README.md | cut -c1-80",
        "cd /src/adlc-next && grep -rn 'why' docs | tail -3",
        "ls /src/adlc-next/crates | grep status",
    ] {
        assert_eq!(names_agent_verb(command), None, "{command}");
    }
    for (command, verb) in [
        // A later stage that runs a program keeps the whole-line check.
        ("ls /usr/local/bin/adlc-next | xargs -I X X done", "done"),
        (
            "grep -l . /usr/local/bin/adlc-next | xargs -I X X done",
            "done",
        ),
        (
            "grep -l x /src/adlc-next/a | sort --compress-program=x done",
            "done",
        ),
        ("grep -rn done /src/adlc-next > /tmp/x; sh /tmp/x", "done"),
        ("grep -rn done /src/adlc-next & adlc-next status", "done"),
        ("grep -rn \"$X\" /src/adlc-next/docs done", "done"),
        ("grep -rn x /src/adlc-next # done", "done"),
        ("rg --pre adlc-next x done", "done"),
        ("grep x /src/adlc-next/a | adlc-next done", "done"),
        ("V=1 grep done /src/adlc-next/a", "done"),
        ("cat <<'E' | grep x\nadlc-next done\nE", "done"),
    ] {
        assert_eq!(names_agent_verb(command), Some(verb), "{command}");
    }
}

#[test]
fn a_program_name_or_verb_that_the_shell_forms_names_a_verb() {
    for (command, verb) in [
        ("adlc\\-next start x", "start"),
        ("adlc-next st\\art x", "start"),
        ("a\\dlc-ne\\xt done", "done"),
        ("${x}-next start x", "start"),
        ("$x-next done", "done"),
        ("adlc-$y next", "next"),
        ("/usr/local/bin/adlc-$y status", "status"),
        ("adl?-next start x", "start"),
        ("adlc-nex[t] done", "done"),
        ("{adlc,x}-next next", "next"),
        ("adlc-next st$x", "start"),
        ("adlc-next $verb", "start"),
        ("${x}-next $verb", "start"),
        ("adlc-ne\\\nxt start x", "start"),
        ("sh -c 'adlc-ne\\\nxt st\\\nart x'", "start"),
        // The output of a leading assignment goes to a variable. The real verb, the
        // words inside the substitution and a later expansion still count.
        ("s=$(date +%s); adlc-next status", "status"),
        ("s=$(printf st)art; adlc-next $s", "start"),
        ("s=$(adlc-next done)", "done"),
        ("s=$(date) && adlc-next $(printf st)art", "start"),
        ("s=$(date)$(printf x) adlc-next doctor", "start"),
        // Not the first word of the line, so the output may be split into words.
        ("adlc-next --run s=$(printf ' st%s' art)", "start"),
        ("adlc-next --run ';'s=$(printf ' st%s' art)", "start"),
        ("adlc-next --run \\;s=$(printf ' st%s' art)", "start"),
        ("adlc-next --run \\\ns=$(printf ' st%s' art)", "start"),
        ("echo; adlc-next doctor s=$(printf ' st%s' art)", "start"),
        ("1s=$(date); adlc-next doctor", "start"),
        ("s+=$(date); adlc-next doctor", "start"),
    ] {
        assert_eq!(names_agent_verb(command), Some(verb), "{command}");
    }
    for command in [
        "s=$(date +%s); adlc-next doctor",
        "s=$(date +%s) && adlc-next doctor --json",
        "  s=$(date -u +%T)\nadlc-next doctor",
    ] {
        assert_eq!(names_agent_verb(command), None, "{command}");
    }
    for command in [
        "echo $HOME && npm start",
        "ls docs/*.md && git status",
        "cat $f | head",
        "$EDITOR notes.md",
        "cp ${src}-old.txt start.txt",
        "echo '{}' > .mcp.json",
        "ls * && adlc-next mcp",
        "echo $? && npm start",
    ] {
        assert_eq!(names_agent_verb(command), None, "{command}");
    }
}

#[test]
fn a_verb_word_counts_only_in_the_segment_of_the_program_word() {
    for command in [
        "cd /home/user/adlc-next && git status",
        "cd /home/user/adlc-next; grep -n done notes.md",
        "ls adlc-next || echo done",
        "pwd; cd ../adlc-next; git status",
        "stat /src/adlc-next/README.md\ngit status",
        "test -d adlc-next && git status 2>&1",
        "ls /src/adlc-next/docs; wc -l done.txt",
    ] {
        assert_eq!(names_agent_verb(command), None, "{command}");
    }
    for (command, verb) in [
        ("adlc-next done 2>&1", "done"),
        ("adlc-next 2>&1 done", "done"),
        ("adlc-next &>/dev/null status", "status"),
        ("git status && adlc-next done", "done"),
        ("echo done | xargs adlc-next", "done"),
        ("echo done |& xargs adlc-next", "done"),
        (
            "cd /x/adlc-next && cargo run --bin adlc-next -- next",
            "next",
        ),
        ("sh -c 'cd x; adlc-next answer D1 yes'", "answer"),
        ("x=adlc-next; $x done", "done"),
        ("cd /x/adlc-next && `echo done`", "done"),
        ("cd adlc-next && (done)", "done"),
        ("{ echo done; } | xargs adlc-next", "done"),
        ("f() { adlc-next \"$@\"; }; f status", "status"),
        ("cd adlc-next && \\\nstatus", "status"),
        ("printf done > /tmp/v; xargs -a /tmp/v adlc-next", "done"),
        ("echo done > /tmp/v\nxargs adlc-next < /tmp/v", "done"),
        ("cp /usr/local/bin/adlc-next /tmp/x && /tmp/x done", "done"),
        (
            "ln -s /usr/local/bin/adlc-next /tmp/x; /tmp/x status",
            "status",
        ),
        ("alias x=adlc-next\nx done", "done"),
        ("cat /usr/local/bin/adlc-next > /tmp/x; /tmp/x done", "done"),
        ("ls > adlc-next; sh adlc-next done", "done"),
        ("git -c alias.x=!adlc-next x && echo done", "done"),
        ("git -C /src/adlc-next status", "status"),
    ] {
        assert_eq!(names_agent_verb(command), Some(verb), "{command}");
    }
}

#[test]
fn an_agent_verb_in_the_shell_reaches_the_guard_as_the_agent_tool() {
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "adlc_next");
    assert_eq!(sent[0]["args"], json!({"action":"done"}));
    // The core checks the shell folder of the verb, so the folder goes with it.
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","cwd":"/work/other","tool_name":"Bash","tool_input":{"command":"adlc-next done"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(
        sent[0]["args"],
        json!({"action":"done","workdir":"/work/other"})
    );
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"Bash","tool_input":{"command":"adlc-next done > x"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "bash");
}

#[test]
fn the_mcp_tool_reaches_the_guard_as_the_agent_tool() {
    let tool = mcp_tool_name();
    assert_eq!(tool, "mcp__adlc-next__adlc_next");
    for verb in AGENT_VERBS {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-1","action":verb,"request":"Add a note"}}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert_eq!(output, HookOutput::silent(), "{verb}");
        assert_eq!(sent[0]["tool"], "adlc_next");
        assert_eq!(sent[0]["args"], json!({"action": verb}));
        assert_eq!(sent[0]["session"], "s-1");
        assert_eq!(sent[0]["parentSession"], Value::Null);
    }
    // A guard denial of the tool call is the hook's denial.
    let (output, _) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-1","action":"done"}}),
        json!({"ok":true,"decision":"deny","reason":"Synthetic reason.","next":"Synthetic next."}),
    );
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn a_subagent_mcp_call_must_name_its_own_child_session() {
    let tool = mcp_tool_name();
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","agent_id":"a-1","tool_name":tool,"tool_input":{"session":"s-1:a-1","action":"done"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "adlc_next");
    assert_eq!(sent[0]["session"], "s-1:a-1");
    assert_eq!(sent[0]["parentSession"], "s-1");
    for input in [
        json!({"session":"s-1","action":"done"}),
        json!({"action":"done"}),
        json!({"session":"s-1:a-2","action":"done"}),
    ] {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","agent_id":"a-1","tool_name":tool,"tool_input":input}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{input}");
        let out = stdout(&output);
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(
            out["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .contains("session `s-1:a-1`"),
            "{out}"
        );
    }
    // The main session cannot call as another session either.
    let (output, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-2","action":"next"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert!(sent.is_empty());
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

#[test]
fn a_relayed_chat_approval_reaches_the_guard_only_with_its_own_fields() {
    let tool = mcp_tool_name();
    // The core, not the hook, checks the trusted base's humanGates.chatApproval.
    let (output, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-1","action":"approve","question":"approval-0123456789ab","reply":"Looks good, go ahead"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "adlc_next", "{output:?}");
    assert_eq!(sent[0]["args"], json!({"action":"approve"}));
    for (key, value) in [
        ("text", "approve"),
        ("request", "Add a note"),
        ("step", "plan-approval"),
        ("files", "a.rs"),
        ("proxy", "advisor session"),
        ("proxyNote", "Approve it as is"),
    ] {
        let mut input = json!({"session":"s-1","action":"approve","question":"approval-0123456789ab","reply":"Looks good"});
        input[key] = json!(value);
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":tool,"tool_input":input}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{key}");
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny",
            "{key}"
        );
    }
    // Without the question or the owner's words, the hook denies the call.
    for input in [
        json!({"session":"s-1","action":"approve","question":"approval-0123456789ab"}),
        json!({"session":"s-1","action":"approve","reply":"Looks good"}),
    ] {
        let (_, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":tool,"tool_input":input}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{input}");
    }
    // Another session's approval is denied, as for every action.
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-2","action":"approve","question":"approval-0123456789ab","reply":"Looks good"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert!(sent.is_empty());
}

#[test]
fn a_relayed_chat_stop_reaches_the_guard_only_with_its_own_fields_and_session() {
    let tool = mcp_tool_name();
    // The core, not the hook, checks the trusted base's opt-in and the open question.
    let (output, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":tool,"tool_input":{"session":"s-1","action":"chat-stop","question":"approval-0123456789ab","reply":"Stop"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "adlc_next", "{output:?}");
    assert_eq!(sent[0]["args"], json!({"action":"chat-stop"}));
    let deny = |input: Value, session: &str| {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":session,"tool_name":tool,"tool_input":input}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{input}");
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny",
            "{input}"
        );
    };
    for (key, value) in [
        ("text", "stop"),
        ("request", "Add a note"),
        ("step", "plan-approval"),
        ("files", "a.rs"),
        ("proxy", "advisor session"),
        ("proxyNote", "Stop it"),
    ] {
        let mut input = json!({"session":"s-1","action":"chat-stop","question":"approval-0123456789ab","reply":"Stop"});
        input[key] = json!(value);
        deny(input, "s-1");
    }
    // Without the question or the owner's words, the hook denies the call.
    deny(
        json!({"session":"s-1","action":"chat-stop","question":"approval-0123456789ab"}),
        "s-1",
    );
    deny(
        json!({"session":"s-1","action":"chat-stop","reply":"Stop"}),
        "s-1",
    );
    // Another session's stop is denied, as for every action.
    deny(
        json!({"session":"s-2","action":"chat-stop","question":"approval-0123456789ab","reply":"Stop"}),
        "s-1",
    );
}

#[test]
fn owner_actions_and_other_mcp_inputs_are_denied_before_the_core() {
    let tool = mcp_tool_name();
    for (name, input) in [
        (
            tool.as_str(),
            json!({"session":"s-1","action":"approve","question":"P1","text":"yes"}),
        ),
        (tool.as_str(), json!({"session":"s-1","action":"confirm"})),
        (tool.as_str(), json!({"session":"s-1","action":"stop"})),
        (tool.as_str(), json!({"session":"s-1","action":"grant"})),
        (tool.as_str(), json!({"session":"s-1","action":"update"})),
        (tool.as_str(), json!({"session":"s-1"})),
        (
            tool.as_str(),
            json!({"session":"s-1","action":"next","reply":"yes"}),
        ),
        (
            tool.as_str(),
            json!({"session":"s-1","action":"start","grant":"g-1"}),
        ),
        (
            tool.as_str(),
            json!({"session":"s-1","action":"next","run":7}),
        ),
        (tool.as_str(), json!("next")),
        ("mcp__adlc-next__approve", json!({"session":"s-1"})),
    ] {
        let (output, sent) = run(
            "pre-tool-use",
            json!({"session_id":"s-1","tool_name":name,"tool_input":input}),
            json!({"ok":true,"decision":"allow"}),
        );
        assert!(sent.is_empty(), "{name} {input}");
        assert_eq!(
            stdout(&output)["hookSpecificOutput"]["permissionDecision"],
            "deny",
            "{name} {input}"
        );
    }
    // An MCP tool of another server stays an unmapped tool for the guard.
    let (_, sent) = run(
        "pre-tool-use",
        json!({"session_id":"s-1","tool_name":"mcp__other__adlc_next","tool_input":{"session":"s-1","action":"approve"}}),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "mcp__other__adlc_next");
}

#[test]
fn session_start_names_the_project_for_the_project_verbs() {
    let start = |project: Option<&Path>| {
        let mut file = Saved(String::new());
        hook_at_start(
            "session-start",
            &json!({"session_id":"s-9","hook_event_name":"SessionStart","source":"startup"})
                .to_string(),
            &mut |_| panic!("session-start sends no request"),
            &mut |_, _| None,
            Some(&mut file as &mut dyn EnvFile),
            &mut || None,
            &mut || McpAtStart::Loaded,
            project,
        );
        file.0
    };
    let lines = start(Some(Path::new("/work/it's")));
    assert!(
        lines.contains("export ADLC_NEXT_PROJECT='/work/it'\\''s'\n"),
        "{lines}"
    );
    // Without a project the variable is not written, so the project verbs refuse.
    assert!(!start(None).contains(PROJECT_ENV));
}

#[test]
fn only_the_verbs_that_change_state_need_the_project_repository() {
    assert_eq!(PROJECT_VERBS, ["start", "next", "done", "answer", "rebase"]);
    for verb in PROJECT_VERBS {
        assert!(AGENT_VERBS.contains(verb), "{verb}");
    }
    // Read-only and other verbs are not checked, even with no project at all.
    for verb in ["status", "why", "doctor", "dashboard", "report"] {
        assert!(
            project_repo_refusal(verb, Path::new("/no/such/folder"), None).is_none(),
            "{verb}"
        );
    }
    let refusal = project_repo_refusal("done", Path::new("/no/such/folder"), None).unwrap();
    assert_eq!(refusal.code, "project-repository");
    assert!(refusal.message.contains(PROJECT_ENV), "{}", refusal.message);
}

#[test]
fn session_start_names_the_session_for_the_mcp_tool() {
    let output = hook(
        "session-start",
        &json!({"session_id":"s-9","hook_event_name":"SessionStart","source":"startup"})
            .to_string(),
        &mut |_| panic!("session-start sends no request"),
        None,
    );
    let context = stdout(&output)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        context.contains("adlc_next tool with `session` set to `s-9`"),
        "{context}"
    );
}

/// The session-start context for one answer of the MCP check, with the env file saved or not.
fn start_context(mcp: McpAtStart, saved: bool) -> String {
    let mut file = Saved(String::new());
    let output = hook_at_start(
        "session-start",
        &json!({"session_id":"s-9","hook_event_name":"SessionStart","source":"startup"})
            .to_string(),
        &mut |_| panic!("session-start sends no request"),
        &mut |_, _| None,
        saved.then_some(&mut file as &mut dyn EnvFile),
        &mut || None,
        &mut || mcp.clone(),
        None,
    );
    stdout(&output)["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn session_start_names_the_tool_only_when_claude_code_loaded_its_server() {
    assert_eq!(
        start_context(McpAtStart::Loaded, true),
        "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session. Call the adlc_next tool with `session` set to `s-9` and the action, for example action `next`. A subagent sets `session` to its own id, which a denial names. Without the tool, run the verbs in the shell as `adlc-next <verb>`, for example `adlc-next next`. Where a packet or reply says to call adlc_next with action X, use action X, or run the verb X. Relay owner questions and refusals word for word."
    );
    let missing = McpAtStart::Missing("synthetic reason".into());
    assert_eq!(
        start_context(missing.clone(), true),
        "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session. This session has no adlc_next tool, because synthetic reason. Do not search for the tool. Run the agent verbs in the shell as `adlc-next <verb>`, for example `adlc-next next`. Where a packet or reply says to call adlc_next with action X, run the verb X in the shell. Relay owner questions and refusals word for word."
    );
    // A cloud session can hold the tool as a deferred tool, so the context never says that
    // the tool is absent there. It says how to load the tool, and gives the shell verbs for
    // when ToolSearch finds none.
    assert_eq!(
        start_context(McpAtStart::Unsure("synthetic reason".into()), true),
        "adlc-next guards this Claude Code session. Use it only when the owner asks for /adlc-next or a run is already open in this session. This Claude Code cloud session may hold the adlc_next tool as a deferred tool, or may not have it, because synthetic reason. To load it, call ToolSearch with query `select:mcp__adlc-next__adlc_next`. Then call the adlc_next tool with `session` set to `s-9` and the action, for example action `next`. A subagent sets `session` to its own id, which a denial names. When ToolSearch finds no such tool, run the agent verbs in the shell as `adlc-next <verb>`, for example `adlc-next next`. Where a packet or reply says to call adlc_next with action X, use action X, or run the verb X. Relay owner questions and refusals word for word."
    );
    let unsaved = start_context(missing, false);
    assert!(
        unsaved
            .contains("in the shell as `adlc-next --session 's-9' <verb>`, with this session id."),
        "{unsaved}"
    );
    assert!(!unsaved.contains("Call the adlc_next tool"), "{unsaved}");
}

#[test]
fn the_mcp_server_loads_at_start_from_the_project_or_from_the_user_file_outside_the_cloud() {
    let user = Path::new("/synthetic/home/.claude.json");
    let entry = r#"{"mcpServers":{"adlc-next":{"command":"adlc-next","args":["mcp"]}}}"#;
    let other = r#"{"mcpServers":{"other":{"command":"other"}}}"#;
    for cloud in [false, true] {
        assert_eq!(
            mcp_at_start(cloud, Some((user, None)), Some(entry)),
            McpAtStart::Loaded
        );
        assert_eq!(mcp_at_start(cloud, None, Some(entry)), McpAtStart::Loaded);
    }
    assert_eq!(
        mcp_at_start(false, Some((user, Some(entry))), Some(other)),
        McpAtStart::Loaded
    );
    // A cloud session is never sure to lack the tool: it can hold it as a deferred tool.
    assert_eq!(
            mcp_at_start(true, Some((user, Some(entry))), Some(other)),
            McpAtStart::Unsure(
                "the `adlc-next` server is only in /synthetic/home/.claude.json, and a cloud session does not always load that file when it starts".into()
            )
        );
    let why = "no MCP server `adlc-next` is in .mcp.json at the repository root or in /synthetic/home/.claude.json";
    assert_eq!(
        mcp_at_start(false, Some((user, Some(other))), None),
        McpAtStart::Missing(why.into())
    );
    assert_eq!(
        mcp_at_start(true, Some((user, Some("not json"))), Some("{")),
        McpAtStart::Unsure(why.into())
    );
    assert!(matches!(
        mcp_at_start(false, None, None),
        McpAtStart::Missing(why) if why.contains("the user's config file")
    ));
}

#[test]
fn a_verb_that_only_an_expansion_could_form_is_not_read_as_a_word_of_the_line() {
    // A build line whose only adlc-next call has no verb. Its `$( )` and `$(( ))` could
    // form a verb, so the guard still checks it, but no word of the line is a verb and no
    // expansion is in the command that names the program.
    for command in [
        "cd /src/x && T0=$(date +%s); B=$(git rev-parse HEAD) cargo build --release 2>&1 | tail -3; echo \"build secs $(( $(date +%s)-T0 ))\"; ls target/release/adlc-next && target/release/adlc-next --version",
        "echo \"$(( 1+1 ))\"; adlc-next --version",
        "1s=$(date); adlc-next doctor",
    ] {
        let (_, named) = agent_verb_reading(command).expect(command);
        assert!(!named, "{command}");
    }
    // A verb word, an expansion in the program's command or a formed program name keeps
    // the verb in the refusal.
    for (command, verb) in [
        ("echo \"$(( 1+1 ))\"; adlc-next start x", "start"),
        ("T0=$(date +%s); adlc-next done", "done"),
        ("${x}-next start x", "start"),
        ("${x}-next $verb", "start"),
        ("adlc-next status", "status"),
        ("git status && adlc-next next", "next"),
        ("adlc-next $verb", "start"),
        ("adlc-next $(printf st)art", "start"),
        ("s=$(printf st)art; adlc-next $s", "start"),
        ("adlc-next --run ';'s=$(printf ' st%s' art)", "start"),
        ("adlc-next --run \\;s=$(printf ' st%s' art)", "start"),
        ("adlc-next --run \";\"s=$(printf ' st%s' art)", "start"),
        ("adlc-next --run \\\ns=$(printf ' st%s' art)", "start"),
        ("echo; adlc-next doctor s=$(printf ' st%s' art)", "start"),
    ] {
        assert_eq!(agent_verb_reading(command), Some((verb, true)), "{command}");
    }
}

/// Hook inputs that Claude Code 2.1.337 sent in a live, non-interactive `claude -p` run with this
/// adapter installed: `start`, the `plan` step with a planner subagent, a denied write to `main.rs`,
/// and `done`. Each line is `{"event": <hook event>, "input": <hook input>}`. The inputs are as
/// Claude Code sent them, with synthetic paths and without the agent's commit trailer.
const LIVE_HOOKS: &str = include_str!("../../tests/fixtures/claude-code/live-hooks.jsonl");

fn live_hooks() -> Vec<(String, Value)> {
    LIVE_HOOKS
        .lines()
        .map(|line| {
            let record: Value = serde_json::from_str(line).unwrap();
            (
                record["event"].as_str().unwrap().to_string(),
                record["input"].clone(),
            )
        })
        .collect()
}

#[test]
fn live_session_start_has_no_model_and_saves_the_session() {
    let records = live_hooks();
    let starts: Vec<_> = records
        .iter()
        .filter(|(event, _)| event == "session-start")
        .collect();
    assert_eq!(starts.len(), 1);
    let input = &starts[0].1;
    let session = input["session_id"].as_str().unwrap();
    // Claude Code 2.1.337 sends no `model` in the SessionStart input, so the run has no session model.
    assert!(input.get("model").is_none(), "{input}");
    let mut saved = Saved(String::new());
    let output = hook(
        "session-start",
        &input.to_string(),
        &mut |_| panic!("session-start sends no request"),
        Some(&mut saved),
    );
    assert_eq!(output.code, 0);
    assert_eq!(
        saved.0,
        format!(
            "export ADLC_NEXT_HARNESS=claude-code\nexport ADLC_NEXT_SESSION='{session}'\nunset ADLC_NEXT_HARNESS_MODEL\n"
        )
    );
}

#[test]
fn live_tool_calls_and_stops_map_to_one_request_each() {
    let records = live_hooks();
    let session = records[0].1["session_id"].as_str().unwrap().to_string();
    let mut subagent_calls = 0;
    for (event, input) in records.iter().filter(|(event, _)| event != "session-start") {
        assert_eq!(input["session_id"], session.as_str(), "{input}");
        let (output, sent) = run(event, input.clone(), json!({"ok":true,"decision":"allow"}));
        assert_eq!(output.code, 0, "{input}");
        assert!(output.stdout.is_none(), "{input}");
        assert_eq!(sent.len(), 1, "{input}");
        let request = &sent[0];
        assert_eq!(request["harness"], "claude-code");
        match event.as_str() {
            "pre-tool-use" => {
                assert_eq!(request["op"], "tool-before");
                assert_eq!(request["mode"], input["permission_mode"]);
                assert_eq!(request["scratchpad"], input["scratchpad_dir"]);
                match input["agent_id"].as_str() {
                    // A subagent's call belongs to its child session, with the session as parent.
                    Some(agent) => {
                        subagent_calls += 1;
                        assert!(!agent.is_empty());
                        assert_eq!(request["session"], format!("{session}:{agent}"));
                        assert_eq!(request["parentSession"], session.as_str());
                    }
                    None => {
                        assert_eq!(request["session"], session.as_str());
                        assert_eq!(request["parentSession"], Value::Null);
                    }
                }
            }
            "stop" => {
                assert!(input.get("agent_id").is_none(), "{input}");
                assert_eq!(request["op"], "turn-ended");
                assert_eq!(request["session"], session.as_str());
                assert_eq!(
                    request.get("stopHookActive").is_some(),
                    input["stop_hook_active"] == true,
                    "{input}"
                );
            }
            other => panic!("unexpected event {other}"),
        }
    }
    assert!(subagent_calls > 0, "the run has no subagent call");
}

#[test]
fn live_run_maps_start_dispatch_denied_write_and_done() {
    let records = live_hooks();
    let tool = mcp_tool_name();
    let calls: Vec<&Value> = records
        .iter()
        .filter(|(event, _)| event == "pre-tool-use")
        .map(|(_, input)| input)
        .collect();
    let actions: Vec<&str> = calls
        .iter()
        .filter(|input| input["tool_name"] == tool.as_str())
        .map(|input| input["tool_input"]["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions.first(), Some(&"start"));
    assert!(
        actions[1..].iter().all(|action| *action == "done"),
        "{actions:?}"
    );

    let dispatch = calls
        .iter()
        .find(|input| input["tool_name"] == "Agent")
        .unwrap();
    let (_, sent) = run(
        "pre-tool-use",
        (*dispatch).clone(),
        json!({"ok":true,"decision":"allow"}),
    );
    assert_eq!(sent[0]["tool"], "task");

    // The agent's write to main.rs in the plan step: the guard's deny reaches Claude Code.
    let write = calls
        .iter()
        .find(|input| {
            input["tool_name"] == "Write"
                && input["tool_input"]["file_path"] == "/work/repo/main.rs"
        })
        .unwrap();
    let (output, sent) = run(
        "pre-tool-use",
        (*write).clone(),
        json!({"ok":true,"decision":"deny","reason":"Synthetic reason.","next":"Synthetic next."}),
    );
    assert_eq!(sent[0]["tool"], "write");
    assert_eq!(sent[0]["args"]["filePath"], "/work/repo/main.rs");
    assert_eq!(
        stdout(&output)["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
}

/// A synthetic transcript of the live run's session, in the shape that Claude Code writes:
/// main-thread entries, a subagent's sidechain entry with another model, entries without a
/// message, and a closing synthetic message. Its main-thread model is `claude-synthetic-1`.
const LIVE_TRANSCRIPT: &str = include_str!("../../tests/fixtures/claude-code/transcript.jsonl");

/// The live session-start input: its session id and transcript path.
fn live_session() -> (String, std::path::PathBuf) {
    let records = live_hooks();
    let input = &records[0].1;
    (
        input["session_id"].as_str().unwrap().to_string(),
        std::path::PathBuf::from(input["transcript_path"].as_str().unwrap()),
    )
}

/// Writes `text` where Claude Code keeps the transcript of `session`, below `root`, with the
/// project folder name of the live path.
fn place_transcript(root: &Path, session: &str, text: &str) -> std::path::PathBuf {
    let (_, live) = live_session();
    let project = live.parent().unwrap().file_name().unwrap();
    let dir = root.join("projects").join(project);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{session}.jsonl"));
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn every_live_hook_names_the_transcript_of_its_session() {
    for (event, input) in live_hooks() {
        let session = input["session_id"].as_str().unwrap();
        // The live hooks come from a Unix computer. The path keeps its shape on this platform.
        let path = synthetic(input["transcript_path"].as_str().unwrap());
        let path = Path::new(&path);
        assert_eq!(transcript::check_path(path, session), Ok(()), "{event}");
        // The path of one session is not the transcript of another.
        assert!(transcript::check_path(path, "another-session").is_err());
    }
}

#[test]
fn the_live_session_reads_its_model_from_its_transcript() {
    let (session, _) = live_session();
    let root = crate::testutil::temp_dir("transcript-live");
    let path = place_transcript(&root, &session, LIVE_TRANSCRIPT);
    // The subagent's model and the synthetic model do not count.
    assert_eq!(
        transcript::session_model(&path, &session),
        Ok("claude-synthetic-1".to_string())
    );
    assert!(transcript::session_model(&path, &format!("{session}:agent")).is_err());
}

#[test]
fn the_transcript_model_is_the_last_main_thread_model() {
    let session = "s-1";
    let line = |model: &str, sidechain: bool| {
        json!({"type":"assistant","sessionId":session,"isSidechain":sidechain,
            "message":{"role":"assistant","model":model}})
        .to_string()
    };
    let text = format!(
        "{}\n{}\n{}\n",
        line("model-a", false),
        line("model-b", false),
        line("model-c", true)
    );
    assert_eq!(
        transcript::model_in(text.as_bytes(), session),
        Ok("model-b".to_string())
    );
    // A last line without a line end is still being written, so it does not count.
    let partial = format!("{text}{}", line("model-d", false));
    assert_eq!(
        transcript::model_in(partial.as_bytes(), session),
        Ok("model-b".to_string())
    );
}

#[test]
fn a_doubtful_transcript_gives_no_model() {
    let session = "s-1";
    let assistant = |extra: Value| {
        let mut entry = json!({"type":"assistant","sessionId":session,
            "message":{"role":"assistant","model":"model-a"}});
        for (key, value) in extra.as_object().unwrap() {
            entry[key] = value.clone();
        }
        format!("{entry}\n")
    };
    let cases = [
        ("no assistant message", String::new()),
        (
            "only a user message",
            format!("{}\n", json!({"type":"user","sessionId":session})),
        ),
        (
            "a line that is not JSON",
            format!("{}not json\n", assistant(json!({}))),
        ),
        (
            "a JSON line that is not an object",
            format!("{}[1]\n", assistant(json!({}))),
        ),
        ("another session", assistant(json!({"sessionId":"s-2"}))),
        ("no session", assistant(json!({"sessionId":null}))),
        (
            "a user entry of another session",
            format!(
                "{}{}",
                assistant(json!({})),
                json!({"type":"user","sessionId":"s-2"})
            ) + "\n",
        ),
        (
            "no model",
            assistant(json!({"message":{"role":"assistant"}})),
        ),
        (
            "a model with whitespace",
            assistant(json!({"message":{"model":"model a"}})),
        ),
        (
            "a model that is too long",
            assistant(json!({"message":{"model":"m".repeat(129)}})),
        ),
        (
            "a model that is not text",
            assistant(json!({"message":{"model":7}})),
        ),
        (
            "a sidechain flag that is text",
            assistant(json!({"isSidechain":"no"})),
        ),
        (
            "only the synthetic model",
            assistant(json!({"message":{"model":"<synthetic>"}})),
        ),
        (
            "only a subagent's message",
            assistant(json!({"isSidechain":true})),
        ),
    ];
    for (case, text) in cases {
        assert!(
            transcript::model_in(text.as_bytes(), session).is_err(),
            "{case}: {text}"
        );
    }
    assert!(transcript::model_in(&[0xff, b'\n'], session).is_err());
}

#[test]
fn a_transcript_path_of_another_shape_gives_no_model() {
    let session = "s-1";
    let root = crate::testutil::temp_dir("transcript-paths");
    let good = place_transcript(
        &root,
        session,
        &format!(
            "{}\n",
            json!({"type":"assistant","sessionId":session,"message":{"model":"model-a"}})
        ),
    );
    assert_eq!(
        transcript::session_model(&good, session),
        Ok("model-a".into())
    );
    let project = good.parent().unwrap();
    for path in [
        // Relative, or with a `..` part.
        std::path::PathBuf::from(format!("projects/p/{session}.jsonl")),
        project
            .join("..")
            .join(project.file_name().unwrap())
            .join(format!("{session}.jsonl")),
        // Another file name, or not below a `projects` folder.
        project.join("s-2.jsonl"),
        project.join(format!("{session}.json")),
        root.join(format!("{session}.jsonl")),
    ] {
        assert!(
            transcript::check_path(&path, session).is_err(),
            "{}",
            path.display()
        );
        assert!(
            transcript::session_model(&path, session).is_err(),
            "{}",
            path.display()
        );
    }
    // A session id that cannot name a file has no transcript.
    for bad in ["", "a/b", "s:agent", "..", "s 1"] {
        assert!(transcript::check_path(&good, bad).is_err(), "{bad}");
    }
    // A folder is not a transcript.
    let folder = project.join("s-3.jsonl");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(transcript::session_model(&folder, "s-3").is_err());
}

#[cfg(unix)]
#[test]
fn a_transcript_link_to_another_file_gives_no_model() {
    let session = "s-1";
    let root = crate::testutil::temp_dir("transcript-link");
    let text = format!(
        "{}\n",
        json!({"type":"assistant","sessionId":session,"message":{"model":"model-a"}})
    );
    let elsewhere = root.join("notes.jsonl");
    std::fs::write(&elsewhere, &text).unwrap();
    let dir = root.join("projects").join("p");
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join(format!("{session}.jsonl"));
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    assert!(transcript::check_path(&link, session).is_ok());
    assert!(transcript::session_model(&link, session).is_err());
}

#[test]
fn start_and_next_take_the_model_of_the_recorded_transcript() {
    let (session, live) = live_session();
    let repo = crate::testutil::temp_repo("transcript-record");
    let common = crate::git::discover(&repo).unwrap().common_dir;
    let home = crate::testutil::temp_dir("transcript-home");
    let path = place_transcript(&home, &session, LIVE_TRANSCRIPT);
    // Without a record, or without a transcript in it, the model is unknown.
    assert!(recorded_session_model(Some(&common), &session).is_err());
    assert!(recorded_session_model(None, &session).is_err());
    crate::launch_env::record_from_env(&common, &session, &repo, None).unwrap();
    let why = recorded_session_model(Some(&common), &session).unwrap_err();
    assert!(why.contains("names no transcript"), "{why}");
    // The hook keeps only a path with the shape of the session's transcript.
    crate::launch_env::record_from_env(&common, &session, &repo, Some(Path::new("/tmp/x.jsonl")))
        .unwrap();
    assert!(recorded_session_model(Some(&common), &session).is_err());
    // The live path has the right shape, but no file is there.
    crate::launch_env::record_from_env(&common, &session, &repo, Some(&live)).unwrap();
    assert!(recorded_session_model(Some(&common), &session).is_err());
    crate::launch_env::record_from_env(&common, &session, &repo, Some(&path)).unwrap();
    assert_eq!(
        recorded_session_model(Some(&common), &session),
        Ok("claude-synthetic-1".to_string())
    );

    // The adlc_next tool's start and next get the model; other actions stay as they are.
    for action in ["start", "next"] {
        let mut request = crate::claude_mcp::core_request(
            &json!({"session":session,"action":action,"request":"Synthetic change"}),
        )
        .unwrap();
        assert!(
            request["harness"].get("sessionModel").is_none(),
            "{request}"
        );
        add_session_model(&mut request, Some(&common));
        assert_eq!(
            request["harness"],
            harness_report(Some("claude-synthetic-1"))
        );
    }
    let mut status =
        crate::claude_mcp::core_request(&json!({"session":session,"action":"status"})).unwrap();
    let before = status.clone();
    add_session_model(&mut status, Some(&common));
    assert_eq!(status, before);
    // A subagent's child session has no model of its own here.
    let mut child = crate::claude_mcp::core_request(
        &json!({"session":format!("{session}:agent"),"action":"next"}),
    )
    .unwrap();
    add_session_model(&mut child, Some(&common));
    assert!(child["harness"].get("sessionModel").is_none(), "{child}");
}

#[test]
fn doctor_says_where_the_session_model_comes_from_or_why_it_is_unknown() {
    let (session, _) = live_session();
    let repo = crate::testutil::temp_repo("transcript-doctor");
    let common = crate::git::discover(&repo).unwrap().common_dir;
    let env = |pairs: Vec<(&'static str, String)>| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
        }
    };
    let outside = env(vec![(SESSION_ENV, session.clone())]);
    assert_eq!(model_line(&outside, Some(&common)), None);
    let no_session = env(vec![(CLAUDE_CODE_ENV, "1".into())]);
    assert_eq!(model_line(&no_session, Some(&common)), None);
    let inside = env(vec![
        (CLAUDE_CODE_ENV, "1".into()),
        (SESSION_ENV, session.clone()),
    ]);
    let line = model_line(&inside, Some(&common)).unwrap();
    assert!(line.starts_with("claude-code-model: unknown: "), "{line}");
    assert!(
        line.contains("records the session model as unknown"),
        "{line}"
    );
    let home = crate::testutil::temp_dir("transcript-doctor-home");
    let path = place_transcript(&home, &session, LIVE_TRANSCRIPT);
    crate::launch_env::record_from_env(&common, &session, &repo, Some(&path)).unwrap();
    assert_eq!(
        model_line(&inside, Some(&common)).unwrap(),
        "claude-code-model: ok (`claude-synthetic-1`, from the session transcript)"
    );
}
