use adlc_signals::{SignalSet, planner_signals};
use serde_json::json;

#[test]
fn planner_cannot_raise_existing_work_from_any_claimed_source() {
    for source in ["request", "branch", "chain"] {
        let hints = json!([{"id":"existing-work","from":source,"reason":"Unchecked commits"}]);
        assert!(planner_signals(&hints, &SignalSet::default()).is_empty());
    }
}

#[test]
fn planner_cannot_raise_existing_test_change_from_any_claimed_source() {
    for source in ["request", "diff", "branch", "chain"] {
        let hints =
            json!([{"id":"existing-test-change","from":source,"reason":"Unchecked test changes"}]);
        assert!(planner_signals(&hints, &SignalSet::default()).is_empty());
    }
}
