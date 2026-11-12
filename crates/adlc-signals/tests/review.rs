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
