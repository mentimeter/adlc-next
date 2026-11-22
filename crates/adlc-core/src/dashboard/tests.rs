use super::*;
use serde_json::json;

fn sample() -> RunState {
    serde_json::from_value(json!({"run":"T-00000000000000000000000001","request":"Synthetic note","branch":"topic","session":"s","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}

#[test]
fn log_clocks_ignore_polling_and_keep_step_entry() {
    let st = sample();
    let facts = derive::LogFacts::from_entries(
        &st,
        &[
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"plan"}}),
            json!({"ts":20,"request":{"op":"done"},"reply":{"ok":true,"step":"build"}}),
            json!({"ts":30,"request":{"op":"next"},"reply":{"ok":true,"step":"build"}}),
            json!({"ts":40,"request":{"op":"done"},"reply":{"ok":false,"step":"review"}}),
            json!({"ts":100,"request":{"op":"status"},"reply":{"ok":true,"step":"review"}}),
        ],
    );
    assert_eq!(facts.started, 10);
    assert_eq!(facts.last_event, 40);
    assert_eq!(facts.step_since, 20);
    assert_eq!(facts.waiting_since, None);
}

#[test]
fn future_event_does_not_underflow() {
    assert_eq!(
        derive::classify(
            &sample(),
            &derive::LogFacts {
                last_event: 100,
                ..Default::default()
            },
            10
        ),
        Some(State::Working)
    );
}

#[test]
fn threshold_boundaries_are_inclusive() {
    let st = sample();
    let facts = derive::LogFacts {
        last_event: 10,
        ..Default::default()
    };
    for (age, expected) in [
        (IDLE_AFTER - 1, State::Working),
        (IDLE_AFTER, State::Idle),
        (STALL_AFTER - 1, State::Idle),
        (STALL_AFTER, State::Stalled),
        (ABANDON_AFTER - 1, State::Stalled),
        (ABANDON_AFTER, State::Abandoned),
    ] {
        assert_eq!(derive::classify(&st, &facts, age + 10), Some(expected));
    }
}

#[test]
fn accepted_answer_starts_a_new_wait_window() {
    let mut st = sample();
    st.waiting_for = WaitingFor::Owner;
    st.questions.push(crate::state::Question {
        id: "q".into(),
        text: "Which?".into(),
        options: vec![],
        recommended: None,
        reason: None,
    });
    let facts = derive::LogFacts::from_entries(
        &st,
        &[
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"questions":[{"id":"q"}]}}),
            json!({"ts":20,"request":{"op":"answer"},"reply":{"ok":true,"questions":[{"id":"q"}]}}),
            json!({"ts":30,"request":{"op":"next"},"reply":{"ok":true,"questions":[{"id":"q"}]}}),
        ],
    );
    assert_eq!(facts.waiting_since, Some(30));
}

#[test]
fn remaining_question_wait_does_not_move_with_refused_done() {
    let mut st = sample();
    st.waiting_for = WaitingFor::Owner;
    st.questions.push(crate::state::Question {
        id: "B".into(),
        text: "Which?".into(),
        options: vec![],
        recommended: None,
        reason: None,
    });
    let entries = vec![
        json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"questions":[{"id":"A"},{"id":"B"}]}}),
        json!({"ts":20,"request":{"op":"answer","question":"A"},"reply":{"ok":true,"questions":[{"id":"B"}]}}),
    ];
    let before = derive::LogFacts::from_entries(&st, &entries).waiting_since;
    assert_eq!(before, Some(20));
    let mut entries = entries;
    for ts in [30, 40] {
        entries.push(json!({"ts":ts,"request":{"op":"done"},"reply":{"ok":false}}));
        assert_eq!(
            derive::LogFacts::from_entries(&st, &entries).waiting_since,
            before
        );
    }
}

#[test]
fn question_saved_by_refused_call_has_a_fixed_wait_fallback() {
    let mut st = sample();
    st.waiting_for = WaitingFor::Owner;
    st.questions.push(crate::state::Question {
        id: "not-run-build".into(),
        text: "Why not?".into(),
        options: vec![],
        recommended: None,
        reason: None,
    });
    let mut entries = vec![
        json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true}}),
        json!({"ts":20,"request":{"op":"done"},"reply":{"ok":false,"refusal":{"code":"dirty-tree"}}}),
    ];
    let before = derive::LogFacts::from_entries(&st, &entries).waiting_since;
    entries.push(json!({"ts":30,"request":{"op":"done"},"reply":{"ok":false}}));
    assert_eq!(
        derive::LogFacts::from_entries(&st, &entries).waiting_since,
        before
    );
}

#[test]
fn completed_step_packets_anchor_finish_without_a_status_field() {
    let mut st = sample();
    st.status = RunStatus::Finished;
    // Engine packets carry step:null and a completed position, not a status field.
    let facts = derive::LogFacts::from_entries(
        &st,
        &[
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build","position":[1,2]}}),
            json!({"ts":20,"request":{"op":"done"},"reply":{"ok":true,"step":null,"position":[2,2]}}),
            json!({"ts":30,"request":{"op":"next"},"reply":{"ok":true,"step":null,"position":[2,2]}}),
        ],
    );
    assert_eq!(facts.finished, Some(20));
    assert_eq!(facts.last_event, 30);
}

#[test]
fn line_height_skips_hyperlink_escapes() {
    let url = "https://example.test/acme/widgets/issues/123";
    let plain = format!("\x1b[28G{url}");
    let linked = format!("\x1b[28G\x1b]8;;{url}\x1b\\{url}\x1b]8;;\x1b\\");
    for cols in [40, 71, 72, 100] {
        assert_eq!(
            view::line_height(&linked, cols),
            view::line_height(&plain, cols),
            "{cols}"
        );
    }
    assert_eq!(view::line_height(&linked, 71), 1);
    assert_eq!(view::line_height(&linked, 70), 2);
    // BEL also ends an OSC sequence.
    assert_eq!(view::line_height(&format!("\x1b]8;;{url}\x07ab"), 2), 1);
}
