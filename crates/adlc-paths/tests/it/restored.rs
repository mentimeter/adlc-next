//! Restores can bring back committed links that are not on disk yet.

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

fn restored_denied(ctx: &StepContext, command: &str) {
    let decision = decide(ctx, "bash", &json!({"command": command}));
    let Decision::Deny { reason, next } = decision else {
        panic!("{command}: {decision:?}");
    };
    assert!(
        reason.contains("may bring back as a link"),
        "{command}: {reason}"
    );
    assert_eq!(
        next,
        "Run the commands separately: restore or check out in one command, then write in the next, so the core can follow any link it brings back."
    );
}

#[test]
fn restored_trailing_dot_place_blocks_its_folded_spelling() {
    let (_scratch, ctx) = context();
    restored_denied(&ctx, "git restore src/x. && echo > src/x/a");
}

#[test]
fn restore_own_operands_are_exempt_but_redirects_are_not() {
    let (_scratch, ctx) = context();
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "git restore src/t src/t/a.rs"})
        ),
        Decision::Allow
    );
    restored_denied(&ctx, "git restore src/t > src/t/log");
}

#[test]
fn moving_or_copying_a_restored_places_parent_is_denied() {
    let (_scratch, ctx) = context();
    for transfer in ["mv", "cp -r", "git mv"] {
        restored_denied(
            &ctx,
            &format!("git restore src/t && {transfer} src src/other"),
        );
    }
}

#[test]
fn restored_places_keep_their_working_folder() {
    let (_scratch, ctx) = context();
    restored_denied(&ctx, "cd src && git restore t && echo x > t/f.rs");
    restored_denied(&ctx, "git restore src/t && cd src && echo x > t/f.rs");
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "cd src && git restore t && echo x > other/f.rs"})
        ),
        Decision::Allow
    );
}

#[test]
fn branch_switches_and_magic_cover_the_whole_worktree_even_after_cd() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    for checkout in [
        "git checkout main",
        "git checkout -b x main",
        "git checkout -B x main",
        "git checkout --orphan x main",
        "git checkout --detach R",
        "git restore ':top:src/a.rs'",
    ] {
        restored_denied(
            &ctx,
            &format!("cd src && {checkout} && echo x > ../other.rs"),
        );
    }
}

#[test]
fn branch_creation_without_a_start_point_allows_unrelated_writes() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    for checkout in [
        "git checkout -b feat",
        "git checkout -B feat",
        "git checkout --orphan feat",
        "git checkout --detach",
    ] {
        assert_eq!(
            decide(
                &ctx,
                "bash",
                &json!({"command": format!("{checkout} && echo x > src/a.rs")})
            ),
            Decision::Allow,
            "{checkout}"
        );
    }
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
fn pathless_patch_restore_covers_other_commands_in_every_order() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    for command in [
        "echo x > src/l/a | git restore -p",
        "git restore -p && cd src && echo x > l/a",
        "cd src && git restore -p && echo x > ../a.rs",
        "cd src && git checkout -fb feat && echo x > ../a.rs",
        "git restore -p > src/log",
        "git checkout -fb feat > src/log",
    ] {
        restored_denied(&ctx, command);
    }
}

#[test]
fn whole_worktree_denial_names_the_place() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    let decision = decide(
        &ctx,
        "bash",
        &json!({"command": "git checkout main && echo x > src/a.rs"}),
    );
    assert!(
        matches!(decision, Decision::Deny { reason, .. } if reason.contains("repository root") && !reason.contains("``"))
    );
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

#[test]
fn unreadable_git_long_options_use_the_existing_broad_text_scan() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    ctx.frozen.clear();
    for option in ["--made-up", "--p", "--pathspec-from=l"] {
        assert_eq!(
            decide(
                &ctx,
                "bash",
                &json!({"command": format!("git restore {option} src/a.rs")})
            ),
            Decision::Allow
        );
        assert!(
            matches!(decide(&ctx, "bash", &json!({"command": format!("git restore {option} ../outside")})), Decision::Deny { reason, next } if reason.contains("Cannot find") && next == "Run the commands separately, or without bash -c.")
        );
    }
}

#[test]
fn glob_places_start_before_the_first_glob_segment() {
    let (_scratch, ctx) = context();
    for pathspec in ["src/*", "src/t?/a.rs", "src/[ab]/a.rs"] {
        restored_denied(
            &ctx,
            &format!("git restore '{pathspec}' && echo x > src/other/f.rs"),
        );
    }
}

#[test]
fn restores_check_all_orders_and_separators() {
    let (_scratch, ctx) = context();
    for separator in ["|", "&", ";", "&&", "||", "\n"] {
        restored_denied(
            &ctx,
            &format!("echo x > src/t/f.rs {separator} git restore src/t"),
        );
    }
}

#[test]
fn other_worktree_changing_git_commands_stay_unknown() {
    let (_scratch, ctx) = context();
    for command in [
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
    ] {
        assert!(matches!(
            decide(&ctx, "bash", &json!({"command": format!("git {command} main")})),
            Decision::Deny { reason, .. } if reason.contains("Cannot find")
        ));
    }
}

fn frozen_restore_denied(ctx: &StepContext, command: &str, whole: bool) {
    let decision = decide(ctx, "bash", &json!({"command": command}));
    let Decision::Deny { reason, next } = decision else {
        panic!("{command}: {decision:?}");
    };
    assert!(
        reason.contains("checkout or restore"),
        "{command}: {reason}"
    );
    if whole {
        assert!(reason.contains("repository root"), "{command}: {reason}");
        assert!(!reason.contains("``"), "{command}: {reason}");
    }
    assert_eq!(
        next,
        "Check out or restore single paths outside the frozen files, such as `git checkout main -- src/a.rs`; switch branches in a step without frozen files."
    );
}

#[test]
fn whole_worktree_forms_alone_check_frozen_files_even_after_cd() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    for command in [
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
    ] {
        frozen_restore_denied(&ctx, command, true);
        frozen_restore_denied(&ctx, &format!("cd src && {command}"), true);
    }
}

#[test]
fn whole_worktree_forms_alone_require_broad_maywrite() {
    let (_scratch, mut ctx) = context();
    ctx.frozen.clear();
    for command in ["git checkout -f", "git restore -p", "git checkout main"] {
        frozen_restore_denied(&ctx, command, true);
    }
}

#[test]
fn restore_places_at_or_above_frozen_paths_are_denied() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    ctx.frozen = vec!["tests/unit/fee_test.rs".into()];
    for command in [
        "git checkout main -- tests",
        "git checkout main -- .",
        "git restore --source main .",
        "cd src && git restore -s main ..",
        "git restore 'tests/u*'",
        "git restore --staged tests",
    ] {
        frozen_restore_denied(&ctx, command, false);
    }
}

#[test]
fn branch_creation_alone_and_exact_restore_paths_stay_allowed() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    for command in [
        "git checkout -b feature",
        "git checkout -B feature",
        "git checkout --orphan feature",
        "git checkout --detach",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    ctx.may_write = vec!["src/a.rs".into()];
    for command in ["git restore src/a.rs", "git checkout main -- src/a.rs"] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}
