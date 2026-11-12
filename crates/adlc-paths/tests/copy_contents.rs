use adlc_conformance::fixture::materialise_paths;
use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

fn reply(command: &str, may_write: &[&str], frozen: &[&str], owned: &[&str]) -> Value {
    let mut input = json!({
        "id": "copy-contents",
        "fixture": {
            "dirs": ["repo/src/a", "repo/src/b", "repo/tests/unit"]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "{fixture}/repo",
            "mayWrite": may_write, "frozen": frozen, "harnessOwned": owned
        },
        "request": {"tool": "bash", "args": {"command": command}}
    });
    let _fixture = materialise_paths(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")),
        &mut input,
    )
    .unwrap();
    tool_before_reply(&input)
}

#[test]
fn recursive_transfers_explain_frozen_descendants_even_when_missing_on_disk() {
    for command in [
        "cp -r src/a/. tests/unit/",
        "cp -rT src/a tests/unit/",
        "cp -rl src/a/. tests/unit",
        "cp -rl -t tests/unit src/a/.",
        "mv tests/unit tests/old",
    ] {
        let reply = reply(
            command,
            &["src/**", "tests/**"],
            &["tests/unit/fee_test.rs"],
            &[],
        );
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("may hold frozen"),
            "{command}: {reply}"
        );
        assert_eq!(
            reply["next"],
            "Copy into a new folder named in full, such as `cp -r src/a tests/unit/a`, or copy single files."
        );
    }
}

#[test]
fn allowing_the_folder_or_a_file_pattern_does_not_cover_its_descendants() {
    let reply = reply("cp -r src/a src/x.rs", &["src/a", "src/*.rs"], &[], &[]);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"].as_str().unwrap().contains("outside it"),
        "{reply}"
    );
}

#[test]
fn harness_owned_subtrees_need_full_coverage_and_never_override_frozen() {
    let allowed = reply("cp -r src/a src/b", &[], &[], &["src/**"]);
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    let denied = reply("cp -r src/a src/b", &[], &["src/b/held.rs"], &["src/**"]);
    assert_eq!(denied["decision"], "deny", "{denied}");
    let denied = reply("cp -r src/a src/x.rs", &[], &[], &["src/a", "src/*.rs"]);
    assert_eq!(denied["decision"], "deny", "{denied}");
}

#[cfg(unix)]
#[test]
fn subtree_checks_follow_existing_destination_links() {
    let mut input = json!({
        "id": "copy-through-alias",
        "fixture": {
            "dirs": ["repo/src/a", "repo/tests/unit"],
            "symlinks": [{"path": "repo/src/alias", "target": "../tests/unit"}]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "{fixture}/repo",
            "mayWrite": ["src/**", "tests/**"],
            "frozen": ["tests/unit/held.rs"], "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": "cp -r src/a src/alias"}}
    });
    let _fixture = materialise_paths(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")),
        &mut input,
    )
    .unwrap();
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("may hold frozen"),
        "{reply}"
    );
}
