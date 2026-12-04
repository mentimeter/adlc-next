//! Contract 8: outside every git checkout, `tool-before` passes, but nothing else reaches
//! a run. A session there cannot act on an open run in another repository.

#[path = "../../adlc-review/tests/support/mod.rs"]
mod support;

use adlc_core::{engine::Engine, steps};
use serde_json::json;
use std::path::Path;

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push((path.display().to_string(), std::fs::read(&path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn a_session_with_no_checkout_passes_tool_calls_but_reaches_no_run() {
    let outside = adlc_conformance::fixture::outside_git_scratch("no-checkout-session");
    let repo = support::Repo::default();
    let guarded = Engine::new(repo.top.clone(), steps::build_steps());
    let started = guarded.handle(&json!({"op":"start","session":"owner","request":"Add a check"}));
    assert_eq!(started["ok"], true, "{started}");
    let runs = repo.top.join(".git/adlc-next");
    let before = snapshot(&runs);

    let loose = Engine::new(outside.path.clone(), steps::build_steps());
    for (tool, args) in [
        ("read", json!({"filePath":"notes.md"})),
        ("write", json!({"filePath":"notes.md","content":"x\n"})),
        ("bash", json!({"command":"ls"})),
    ] {
        let reply = loose.handle(&json!({
            "op":"tool-before", "session":"owner", "harness":"opencode",
            "tool":tool, "args":args
        }));
        assert_eq!(reply["decision"], "allow", "{tool}: {reply}");
    }
    // Every other op still needs a checkout, so the same session id cannot act on the run.
    for request in [
        json!({"op":"next","session":"owner"}),
        json!({"op":"done","session":"owner"}),
        json!({"op":"status","session":"owner"}),
        json!({"op":"start","session":"owner","request":"Another change"}),
        json!({"op":"confirm","session":"owner","kind":"stop"}),
    ] {
        let reply = loose.handle(&request);
        assert_eq!(reply["ok"], false, "{request}: {reply}");
        assert_eq!(reply["refusal"]["code"], "no-repo", "{request}: {reply}");
    }
    assert_eq!(snapshot(&runs), before, "the open run's state changed");
}
