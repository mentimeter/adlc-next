//! A scoped commit may carry a second `-m` that holds only `Key: value` trailer lines.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn test_first() -> StepContext {
    StepContext {
        harness: "claude-code".into(),
        root: "/repo".into(),
        step: "test-first".into(),
        may_write: vec!["tests/**/*.rs".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn decision(command: &str) -> Decision {
    decide(&test_first(), "bash", &json!({ "command": command }))
}

#[test]
fn a_second_message_of_trailer_lines_passes() {
    for command in [
        "git commit -m \"test: cover quiet\" -m \"Co-Authored-By: A Person <a@example.test>\" -- tests/a.rs",
        "git commit -m \"test: cover quiet\" -m \"Co-Authored-By: A Person <a@example.test>\nRun-Id: T-1\" -- tests/a.rs",
        "git commit -q -m \"test: cover quiet\" -m \"Signed-off-by: A Person <a@example.test>\" -- tests/a.rs",
        "git add -- tests/a.rs && git commit -m x -m \"Session: https://example.test/s/1\" -- tests/a.rs",
    ] {
        assert_eq!(decision(command), Decision::Allow, "{command}");
    }
}

#[test]
fn other_second_messages_stay_denied() {
    for command in [
        // Prose, a blank line, an empty value or a bad key is not a trailer.
        "git commit -m x -m \"More words about the change\" -- tests/a.rs",
        "git commit -m x -m \"Run-Id: T-1\n\nMore words\" -- tests/a.rs",
        "git commit -m x -m \"Run-Id: \" -- tests/a.rs",
        "git commit -m x -m \"Run Id: T-1\" -- tests/a.rs",
        "git commit -m x -m \"-Run: T-1\" -- tests/a.rs",
        "git commit -m x -m \"\" -- tests/a.rs",
        // At most two messages, one quiet flag, and no other options.
        "git commit -m x -m \"A: b\" -m \"C: d\" -- tests/a.rs",
        "git commit -q -q -m x -m \"A: b\" -- tests/a.rs",
        "git commit -m x -m \"A: b\" --no-verify -- tests/a.rs",
        "git commit -m x -m -- tests/a.rs",
        // The trailer text is literal.
        "git commit -m x -m \"Run-Id: $RUN\" -- tests/a.rs",
        // The paths stay inside mayWrite.
        "git commit -m x -m \"A: b\" -- src/lib.rs",
    ] {
        assert!(
            matches!(decision(command), Decision::Deny { .. }),
            "{command}"
        );
    }
}

#[test]
fn the_scoped_commit_hint_names_the_trailer_message() {
    let Decision::Deny { next, .. } = decision("git commit -m x -m \"More words\" -- tests/a.rs")
    else {
        panic!("expected a denial");
    };
    assert!(
        next.contains("A second `-m` may hold only `Key: value` trailer lines."),
        "{next}"
    );
    assert!(
        next.contains("Put a body paragraph inside the first `-m`."),
        "{next}"
    );
}
