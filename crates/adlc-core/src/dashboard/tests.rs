use super::*;
use serde_json::json;

fn sample() -> RunState {
    serde_json::from_value(json!({"run":"T-00000000000000000000000001","request":"Synthetic note","branch":"topic","session":"s","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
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
        ..Default::default()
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
        ..Default::default()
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

#[test]
fn the_open_step_fills_with_its_time_and_never_closes_itself() {
    let min = 60 * 1000;
    let times = |step_since, last_event| Times {
        started: 1,
        last_event,
        step_since,
        waiting_since: None,
        finished: None,
    };
    // (state, step_since, last_event, now, typical, part)
    for (state, since, last, now, typical, part) in [
        (State::Working, 1, 1, 1, None, 0),
        (State::Working, 1, 1, 1 + 5 * min, None, 333),
        (State::Working, 1, 1, 1 + 10 * min, None, 500),
        (State::Waiting, 1, 1, 1 + 30 * min, None, 750),
        (State::Working, 1, 1, 1 + 2 * min, Some(2 * min), 500),
        (State::Working, 1, 1, 1 + 3 * min, Some(min), 750),
        (State::Working, 1, 1, u64::MAX, Some(1), 999),
        (State::Working, 1, 1, 1 + 5 * min, Some(0), 333),
        (State::Working, 0, 1, 1 + 5 * min, None, 0),
        (State::Stalled, 1, 1 + 10 * min, 1 + 99 * min, None, 500),
        (State::Failed, 1, 1 + 10 * min, 1 + 99 * min, None, 500),
        (State::Idle, 1, 1 + 10 * min, 1 + 14 * min, None, 500),
    ] {
        let elapsed = step_elapsed(state, &times(since, last), now);
        assert_eq!(
            step_part(elapsed, typical),
            part,
            "{state:?} since {since} last {last} now {now} typical {typical:?}"
        );
    }
}
