use serde_json::{Value, json};
use std::path::Path;

/// Done when 6 and 8: the extension's pure search and transition rules run in Node.
#[test]
fn openchamber_extension_search_and_transition_rules_run_in_node() {
    if adlc_conformance::test_env::skip_without_node(
        "openchamber_extension::openchamber_extension_search_and_transition_rules_run_in_node",
    ) {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the workspace root");
    let script = r#"
import { runSessions, runTranscriptHit } from './apps/openchamber/src/shared/model.ts';
import { emptyTransitionState, updateTransitions, visibleTransitions } from './apps/openchamber/src/shared/transitions.ts';

const hits = new Map([
  ['ses_open', { snippet: '', matchCount: 2 }],
  ['ses_holder', { snippet: 'holder passage', matchCount: 3 }],
  ['ses_child', { snippet: 'child passage', matchCount: 4 }],
]);
const start = updateTransitions(emptyTransitionState(), [
  { id: 'a', title: 'A', column: 'working' },
  { id: 'b', title: 'B', column: 'working' },
], 1000);
const moved = updateTransitions(start, [
  { id: 'a', title: 'A', column: 'done' },
  { id: 'b', title: 'B', column: 'done' },
], 2000);
const hidden = visibleTransitions(moved, new Set(['b']));
const shown = visibleTransitions(moved, new Set(['a', 'b']));
const result = {
  sessions: runSessions({ session: { open: 'ses_open', holder: 'ses_holder' }, sessions: ['ses_holder', 'ses_child'] }),
  rollup: runTranscriptHit({ session: { open: 'ses_open', holder: 'ses_holder' } }, hits),
  none: runTranscriptHit({ session: null }, hits),
  hiddenGhosts: hidden.ghosts.map((ghost) => ghost.id),
  hiddenArrivals: Object.keys(hidden.arrivals),
  trackedGhosts: moved.ghosts.map((ghost) => ghost.id),
  shownGhosts: shown.ghosts.map((ghost) => ghost.id),
  shownArrivals: Object.keys(shown.arrivals),
  shownKeepsState: shown === moved,
};
console.log(JSON.stringify(result));
"#;
    let output = std::process::Command::new("node")
        .args(["--input-type=module", "--eval", script])
        .current_dir(root)
        .output()
        .expect("node starts");
    assert!(output.status.success(), "{output:?}");
    let value: Value = serde_json::from_slice(&output.stdout).expect("node prints JSON");
    assert_eq!(
        value,
        json!({
            "sessions": ["ses_open", "ses_holder", "ses_child"],
            "rollup": {"snippet": "holder passage", "matchCount": 5},
            "none": null,
            "hiddenGhosts": ["b"],
            "hiddenArrivals": ["b"],
            "trackedGhosts": ["a", "b"],
            "shownGhosts": ["a", "b"],
            "shownArrivals": ["a", "b"],
            "shownKeepsState": true,
        })
    );
}
