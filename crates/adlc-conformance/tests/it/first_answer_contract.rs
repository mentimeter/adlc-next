use adlc_conformance::vectors;
use std::fs;

#[test]
fn the_opencode_adapter_waits_sixty_seconds_for_the_first_answer() {
    let root = vectors::repo_root();
    let plugin = fs::read_to_string(root.join("adapters/opencode/undo.mjs")).unwrap();
    assert!(
        plugin.contains("const FIRST_ANSWER = 60000;"),
        "the OpenCode adapter must wait 60 s for a new core's first answer, as §7.3 says"
    );
    assert!(
        plugin.contains("answered ? p.timeout : FIRST_ANSWER"),
        "the OpenCode adapter must run a request's own limit only after the core's first answer"
    );
}
