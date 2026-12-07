//! Restores can bring back committed links that are not on disk yet.

use crate::table::{Want, expect, reason, report};
use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::fs;
#[cfg(unix)]
use std::path::Path;

fn context() -> (Scratch, StepContext) {
    let scratch = adlc_conformance::target_scratch!("restored");
    let root = scratch.path.canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into()],
        frozen: vec!["tests/**".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    (scratch, ctx)
}

#[cfg(unix)]
#[test]
fn restore_globs_also_select_literal_folder_descendants() {
    let (_scratch, mut ctx) = context();
    let literal = Path::new(&ctx.root).join("src/*.rs");
    fs::create_dir_all(&literal).unwrap();
    fs::write(literal.join("evil.txt"), "").unwrap();
    ctx.may_write = vec!["src/**/*.rs".into()];
    ctx.frozen.clear();
    for command in ["git restore 'src/*.rs'", "git checkout -- 'src/*.rs'"] {
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        match decision {
            Decision::Deny { reason, next } => {
                assert!(reason.contains("outside step"), "{reason}");
                assert!(next.contains("restore single paths"), "{next}");
            }
            _ => panic!("must deny {command}: {decision:?}"),
        }
    }
}

const BRINGS_BACK: Want = Want::Deny {
    reason: &["may bring back as a link"],
    next: &[
        "Run the commands separately: restore or check out in one command, then write in the next, so the core can follow any link it brings back.",
    ],
};

const BRINGS_BACK_WORKTREE: Want = Want::Deny {
    reason: &["may bring back as a link", "repository root"],
    next: &["Run the commands separately"],
};

const FROZEN_NEXT: &str = "Check out or restore single paths outside the frozen files, such as `git checkout main -- src/a.rs`; switch branches in a step without frozen files.";

const FROZEN: Want = Want::Deny {
    reason: &["checkout or restore"],
    next: &[FROZEN_NEXT],
};

const FROZEN_WORKTREE: Want = Want::Deny {
    reason: &["checkout or restore", "repository root"],
    next: &[FROZEN_NEXT],
};

const UNKNOWN: Want = reason(&["Cannot find"]);

/// One row: group, mayWrite, frozen, command and the expected decision.
type Row = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    String,
    Want,
);

#[test]
fn restores_and_checkouts_get_the_right_decision() {
    // The steps: `src/**` with `tests/**` frozen is the default.
    let src: &[&str] = &["src/**"];
    let all: &[&str] = &["**"];
    let tests: &[&str] = &["tests/**"];
    let none: &[&str] = &[];
    let fee: &[&str] = &["tests/unit/fee_test.rs"];
    // (group, mayWrite, frozen, command, expected)
    let mut rows: Vec<Row> = Vec::new();
    let mut add = |group: &'static str, may_write, frozen, commands: &[String], want: Want| {
        for command in commands {
            rows.push((group, may_write, frozen, command.clone(), want));
        }
    };
    let texts = |commands: &[&str]| commands.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    add(
        "a restored place blocks writes through it",
        src,
        tests,
        &texts(&[
            "git restore src/x. && echo > src/x/a",
            "git restore src/t > src/t/log",
            "cd src && git restore t && echo x > t/f.rs",
            "git restore src/t && cd src && echo x > t/f.rs",
        ]),
        BRINGS_BACK,
    );
    add(
        "a restore's own operands and other folders are exempt",
        src,
        tests,
        &texts(&[
            "git restore src/t src/t/a.rs",
            "cd src && git restore t && echo x > other/f.rs",
        ]),
        Want::Allow,
    );
    add(
        "moving or copying a restored place's parent is denied",
        src,
        tests,
        &["mv", "cp -r", "git mv"].map(|t| format!("git restore src/t && {t} src src/other")),
        BRINGS_BACK,
    );
    add(
        "glob places start before the first glob segment",
        src,
        tests,
        &["src/*", "src/t?/a.rs", "src/[ab]/a.rs"]
            .map(|p| format!("git restore '{p}' && echo x > src/other/f.rs")),
        BRINGS_BACK,
    );
    add(
        "restores check all orders and separators",
        src,
        tests,
        &["|", "&", ";", "&&", "||", "\n"]
            .map(|s| format!("echo x > src/t/f.rs {s} git restore src/t")),
        BRINGS_BACK,
    );
    add(
        "other worktree-changing git commands stay unknown",
        src,
        tests,
        &[
            "switch",
            "reset",
            "stash",
            "merge",
            "pull",
            "rebase",
            "cherry-pick",
            "revert",
            "am",
            "apply",
        ]
        .map(|c| format!("git {c} main")),
        UNKNOWN,
    );
    add(
        "branch switches and magic cover the whole worktree even after cd",
        all,
        tests,
        &[
            "git checkout main",
            "git checkout -b x main",
            "git checkout -B x main",
            "git checkout --orphan x main",
            "git checkout --detach R",
            "git restore ':top:src/a.rs'",
        ]
        .map(|c| format!("cd src && {c} && echo x > ../other.rs")),
        BRINGS_BACK,
    );
    add(
        "a whole-worktree denial names the place",
        all,
        tests,
        &texts(&["git checkout main && echo x > src/a.rs"]),
        BRINGS_BACK_WORKTREE,
    );
    add(
        "branch creation without a start point allows unrelated writes",
        all,
        tests,
        &[
            "git checkout -b feat",
            "git checkout -B feat",
            "git checkout --orphan feat",
            "git checkout --detach",
        ]
        .map(|c| format!("{c} && echo x > src/a.rs")),
        Want::Allow,
    );
    add(
        "a pathless patch restore covers other commands in every order",
        all,
        tests,
        &texts(&[
            "echo x > src/l/a | git restore -p",
            "git restore -p && cd src && echo x > l/a",
            "cd src && git restore -p && echo x > ../a.rs",
            "cd src && git checkout -fb feat && echo x > ../a.rs",
            "git restore -p > src/log",
            "git checkout -fb feat > src/log",
        ]),
        BRINGS_BACK,
    );
    for option in ["--made-up", "--p", "--pathspec-from=l"] {
        add(
            "unreadable git long options use the broad text scan",
            all,
            none,
            &[format!("git restore {option} src/a.rs")],
            Want::Allow,
        );
        add(
            "unreadable git long options use the broad text scan",
            all,
            none,
            &[format!("git restore {option} ../outside")],
            Want::Deny {
                reason: &["Cannot find"],
                next: &["Run the commands separately, or without bash -c."],
            },
        );
    }
    let whole = [
        "git checkout main",
        "git checkout -b feature main",
        "git checkout -B feature main",
        "git checkout --orphan feature main",
        "git checkout --detach main",
        "git checkout -f",
        "git checkout --force",
        "git checkout -fb feature",
        "git checkout main --",
        "git checkout",
        "git restore -p",
        "git restore --patch",
        "git restore ':/'",
    ];
    add(
        "whole-worktree forms alone check frozen files",
        all,
        tests,
        &texts(&whole),
        FROZEN_WORKTREE,
    );
    add(
        "whole-worktree forms alone check frozen files after cd",
        all,
        tests,
        &whole.map(|c| format!("cd src && {c}")),
        FROZEN_WORKTREE,
    );
    add(
        "whole-worktree forms alone require a broad mayWrite",
        src,
        none,
        &texts(&["git checkout -f", "git restore -p", "git checkout main"]),
        FROZEN_WORKTREE,
    );
    add(
        "restore places at or above frozen paths are denied",
        all,
        fee,
        &texts(&[
            "git checkout main -- tests",
            "git checkout main -- .",
            "git restore --source main .",
            "cd src && git restore -s main ..",
            "git restore 'tests/u*'",
            "git restore --staged tests",
        ]),
        FROZEN,
    );
    add(
        "branch creation alone stays allowed",
        all,
        tests,
        &texts(&[
            "git checkout -b feature",
            "git checkout -B feature",
            "git checkout --orphan feature",
            "git checkout --detach",
        ]),
        Want::Allow,
    );
    add(
        "exact restore paths stay allowed",
        &["src/a.rs"],
        tests,
        &texts(&["git restore src/a.rs", "git checkout main -- src/a.rs"]),
        Want::Allow,
    );

    let (_scratch, base) = context();
    let mut failures = Vec::new();
    for (group, may_write, frozen, command, want) in rows {
        let mut ctx = base.clone();
        ctx.may_write = may_write.iter().map(|p| p.to_string()).collect();
        ctx.frozen = frozen.iter().map(|p| p.to_string()).collect();
        let got = decide(&ctx, "bash", &json!({ "command": command }));
        // A denial that names the repository root never shows an empty name.
        if let Decision::Deny { reason, .. } = &got
            && reason.contains("``")
        {
            failures.push(format!("{group}: {command}: empty name in {reason}"));
        }
        expect(&mut failures, format!("{group}: {command}"), got, want);
    }
    report(failures);
}

#[test]
fn forced_checkout_and_pathless_patch_vectors_name_the_whole_worktree() {
    let (_scratch, mut ctx) = context();
    let cases = adlc_conformance::vectors::load("path-rules/tool-before.jsonl").unwrap();
    let mut checked = 0;
    let mut failures = Vec::new();
    for case in cases
        .iter()
        .filter(|case| case.id().starts_with("tool-before.git-pathless-"))
    {
        checked += 1;
        ctx.may_write = serde_json::from_value(case.value["context"]["mayWrite"].clone()).unwrap();
        ctx.frozen = serde_json::from_value(case.value["context"]["frozen"].clone()).unwrap();
        let decision = decide(&ctx, "bash", &case.value["request"]["args"]);
        let passed = match (
            &decision,
            case.value["expect"]["decision"].as_str().unwrap(),
        ) {
            (Decision::Allow, "allow") => true,
            (Decision::Deny { reason, next }, "deny") => {
                reason.contains("may bring back as a link")
                    && reason.contains("repository root")
                    && next
                        == "Run the commands separately: restore or check out in one command, then write in the next, so the core can follow any link it brings back."
            }
            _ => false,
        };
        if !passed {
            failures.push(format!("{}: {decision:?}", case.id()));
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn review_vectors_have_specific_denials_in_frozen_and_broad_steps() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    let cases = adlc_conformance::vectors::load("path-rules/tool-before.jsonl").unwrap();
    let mut failures = Vec::new();
    for case in cases
        .iter()
        .filter(|case| case.id().starts_with("tool-before.git-review-"))
    {
        let command = case.value["request"]["args"]["command"].as_str().unwrap();
        ctx.frozen = serde_json::from_value(case.value["context"]["frozen"].clone()).unwrap();
        ctx.may_write = serde_json::from_value(case.value["context"]["mayWrite"].clone()).unwrap();
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        let passed = match (
            &decision,
            case.value["expect"]["decision"].as_str().unwrap(),
        ) {
            (Decision::Allow, "allow") => true,
            (Decision::Deny { reason, next }, "deny")
                if case.value["note"] == "Unknown option or pathspec file." =>
            {
                reason.contains("Cannot find") && !next.is_empty()
            }
            (Decision::Deny { reason, next }, "deny") => {
                reason.contains("may bring back as a link") && next.contains("restore or check out")
            }
            _ => false,
        };
        if !passed {
            failures.push(format!("{}: {command}: {decision:?}", case.id()));
        }
    }
    assert!(
        cases
            .iter()
            .any(|case| case.id().starts_with("tool-before.git-review-"))
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
