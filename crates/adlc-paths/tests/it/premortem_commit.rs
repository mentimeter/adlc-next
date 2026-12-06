//! The premortem step commits the subagent's answer file in the scoped form, and nothing else.
//! A here-document with reserved words names the words, also for plain notes.

use adlc_paths::decide::{
    Decision, PARSE_ERROR_NEXT, PARSE_ERROR_REASON, StepContext, TEST_FIRST_DATA_NEXT, decide,
};
use serde_json::json;

const ANSWER: &str = ".adlc/changes/T-1/premortem.json";

fn premortem() -> StepContext {
    StepContext {
        harness: "claude-code".into(),
        root: "/repo".into(),
        step: "premortem".into(),
        may_write: vec![ANSWER.into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn bash(ctx: &StepContext, command: &str) -> Decision {
    decide(ctx, "bash", &json!({ "command": command }))
}

#[test]
fn premortem_commits_its_answer_in_the_scoped_form() {
    let ctx = premortem();
    for command in [
        format!("git add -- {ANSWER}"),
        format!("git commit -m \"Premortem\" -- {ANSWER}"),
        format!("git add -- {ANSWER} && git commit -m \"Premortem\" -- {ANSWER}"),
    ] {
        assert_eq!(bash(&ctx, &command), Decision::Allow, "{command}");
    }
}

#[test]
fn premortem_commits_nothing_outside_its_answer() {
    let ctx = premortem();
    for command in [
        "git add -- src/lib.rs".to_string(),
        "git add -- .adlc/changes/T-1/spec.md".to_string(),
        "git add -- .adlc/changes/T-1".to_string(),
        format!("git commit -m Premortem -- {ANSWER} src/lib.rs"),
        format!("git add {ANSWER}"),
        format!("git add -f -- {ANSWER}"),
        "git commit -m Premortem".to_string(),
        "git commit -am Premortem".to_string(),
        format!("git -C /other add -- {ANSWER}"),
    ] {
        assert!(
            matches!(bash(&ctx, &command), Decision::Deny { .. }),
            "{command}"
        );
    }
}

#[test]
fn a_here_document_with_reserved_words_names_the_words_and_a_route_for_notes() {
    let mut ctx = premortem();
    ctx.step = "build".into();
    ctx.may_write = vec!["**".into()];
    // Reserved words in a body stay a denial when the body may reach another program or
    // the shell may expand it (contract 8, "Hidden code, heredocs and nesting").
    for command in [
        "cat <<'EOF' | tee notes.md\nThe owner runs adlc-next approve later.\nEOF",
        "cat > notes.md <<EOF\nThe proof is under refs/adlc in $HOME.\nEOF",
    ] {
        let Decision::Deny { reason, next } = bash(&ctx, command) else {
            panic!("{command}: expected a denial");
        };
        assert_eq!(reason, PARSE_ERROR_REASON);
        assert_eq!(next, PARSE_ERROR_NEXT);
        assert!(reason.contains("even in plain notes"), "{reason}");
        assert!(next.contains("write the text to a file"), "{next}");
    }
    // Plain notes pass. Notes with reserved words pass too when the body is data for a
    // plain `cat`, and so does the write tool with the words.
    for command in [
        "cat > notes.md <<'EOF'\nplain notes\nEOF",
        "cat > notes.md <<'EOF'\nThe owner runs adlc-next approve later.\nEOF",
        "cat > notes.md <<'EOF'\nThe proof is under refs/adlc.\nEOF",
    ] {
        assert_eq!(bash(&ctx, command), Decision::Allow, "{command}");
    }
    assert_eq!(
        decide(
            &ctx,
            "write",
            &json!({"filePath": "/repo/notes.md", "content": "The owner runs adlc-next approve later.\n"})
        ),
        Decision::Allow
    );
}

#[test]
fn a_test_first_write_to_a_data_file_says_that_data_waits_for_build() {
    let mut ctx = premortem();
    ctx.step = "test-first".into();
    ctx.may_write = vec!["tests/**/*.rs".into()];
    let Decision::Deny { next, .. } = decide(
        &ctx,
        "write",
        &json!({"filePath": "/repo/conformance/vectors/run-state/stats.jsonl", "content": "{}"}),
    ) else {
        panic!("a data file is outside test-first");
    };
    assert!(next.ends_with(TEST_FIRST_DATA_NEXT), "{next}");
    // Other steps keep the plain next action.
    let Decision::Deny { next, .. } = bash(&premortem(), "echo x > notes.md") else {
        panic!("outside premortem");
    };
    assert!(!next.contains(TEST_FIRST_DATA_NEXT), "{next}");
}
