use adlc_signals::{SignalSet, planner_signals};
use serde_json::json;

#[test]
fn planner_cannot_raise_existing_work_signals_from_any_claimed_source() {
    for (id, sources) in [
        ("existing-work", &["request", "branch", "chain"][..]),
        (
            "existing-test-change",
            &["request", "diff", "branch", "chain"][..],
        ),
    ] {
        for source in sources {
            let hints = json!([{"id":id,"from":source,"reason":"Unchecked work"}]);
            let raised = planner_signals(&hints, &SignalSet::default());
            assert!(raised.is_empty(), "{id} from {source}");
        }
    }
}
