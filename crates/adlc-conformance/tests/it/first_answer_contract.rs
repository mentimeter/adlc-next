use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end} after {start}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn contract_starts_the_first_limit_at_the_first_answer() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### The first answer of a new core",
        "#### A missed reply limit",
    );
    for text in [
        "So a request's limit starts only when the core first answers.",
        "A work frame or a reply for a pending request counts as an answer.",
        "Until the core's first answer, the oldest pending request does not run its own limit. It waits up to 60 s for that answer instead.",
        "A reply to a newer request starts the 10 s limit of the oldest one.",
        "When the 60 s wait ends without an answer, the oldest request has missed its limit.",
        "So a core that never answers stops with the timeout cause, at most 120 s after the first request.",
        "A core that exits, refuses or sends an invalid line during the wait stops with that cause",
        "Later requests to the same core keep their usual limits.",
        "A core that the adapter starts again after a stop is a new core.",
    ] {
        assert!(rule.contains(text), "§7.3 must say {text}");
    }
}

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
