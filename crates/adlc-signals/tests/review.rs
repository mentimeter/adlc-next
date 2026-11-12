use adlc_signals::{Diff, FileChange, RepoRules, SignalId, Status, diff_rules};

fn deterministic_behavior(path: &str, old: &str, new: &str) {
    let outcome = diff_rules(&Diff { files: vec![FileChange {
        path: path.into(), status: Status::Modified, old: Some(old.into()), new: Some(new.into()), binary: false,
    }] }, &RepoRules::default());
    assert!(outcome.undecided.is_empty(), "{path}: {:?}", outcome.undecided);
    assert!(outcome.raised.iter().any(|s| s.id == SignalId::BehaviorChange), "{path}");
}

#[test]
fn token_rewraps_preserve_newline_significant_languages_and_line_comments() {
    for ext in ["sh","bash","zsh","js","mjs","cjs","jsx","ts","tsx","rb","go","swift","kt","scala","lua","r"] {
        deterministic_behavior(&format!("x.{ext}"), "first\nsecond", "first second");
    }
    for marker in ["//", "#", "--", ";;"] {
        deterministic_behavior("x.rs", &format!("{marker} note\nexecute()"), &format!("{marker} note execute()"));
    }
    deterministic_behavior("deploy", "#!/bin/sh\nfirst\nsecond", "#!/bin/sh\nfirst second");
}
#[test]
fn executable_doc_names_dependency_lists_and_fixture_text_are_code() {
    for path in ["src/CHANGELOG_writer.py", "LICENSE_check.sh", "CMakeLists.txt", "requirements.txt", "requirements-dev.txt", "constraints.txt", "constraints-build.txt", "tests/golden/expected.txt", "test/example.md", "testdata/input.rst", "fixtures/page.adoc", "__snapshots__/result.txt", "golden/expected.markdown"] {
        deterministic_behavior(path, "before", "after");
    }
    deterministic_behavior("fixtures/expected.txt", "a\nb", " a\nb ");
    for path in ["LICENSE", "LICENSE-MIT", "LICENSE.md", "CHANGELOG", "CHANGELOG-2026", "CHANGELOG.rst", "README.txt"] {
        let reply = adlc_signals::conformance::rules_reply(&serde_json::json!({"phase":"diff","files":[{"path":path,"status":"M","old":"before","new":"after"}]}));
        assert_eq!(reply["signals"], serde_json::json!([]), "{path}");
    }
}
