use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context(step: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: vec![".adlc/changes/T-x/**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn run(ctx: &StepContext, command: &str) -> Decision {
    decide(
        ctx,
        "bash",
        &json!({"command": command, "workdir": ctx.root}),
    )
}

#[test]
fn the_commit_form_that_planning_names_passes() {
    for step in ["plan", "plan-approval"] {
        let ctx = context(step);
        for command in [
            "git add -- .adlc/changes/T-x",
            "git commit -m \"Plan files\" -- .adlc/changes/T-x",
            "git add -- .adlc/changes/T-x/spec.md .adlc/changes/T-x/ticket.json",
        ] {
            assert_eq!(run(&ctx, command), Decision::Allow, "{step}: {command}");
        }
    }
}

#[test]
fn a_list_of_scoped_commit_forms_passes() {
    for step in ["plan", "questions", "plan-approval", "test-first"] {
        let ctx = context(step);
        let command = "git add -- .adlc/changes/T-x && git commit -m x -- .adlc/changes/T-x";
        assert_eq!(run(&ctx, command), Decision::Allow, "{step}: {command}");
    }
}

#[test]
fn other_commit_forms_get_the_accepted_form() {
    for step in ["plan", "questions", "plan-approval", "test-first"] {
        let ctx = context(step);
        for command in [
            "git add .adlc/changes/T-x/spec.md .adlc/changes/T-x/ticket.json",
            "git commit -am x",
            "git -c core.hooksPath=/dev/null add .adlc/changes/T-x",
        ] {
            let Decision::Deny { next, .. } = run(&ctx, command) else {
                panic!("{step}: {command} was allowed");
            };
            assert!(
                next.contains("`git add -- <paths>`")
                    && next.contains("`git commit -m \"<message>\" -- <paths>`"),
                "{step}: {command}: {next}"
            );
        }
    }
}

#[test]
fn other_refusals_keep_their_own_advice() {
    let ctx = context("plan");
    let Decision::Deny { next, .. } = run(&ctx, "touch src/x") else {
        panic!("touch src/x was allowed");
    };
    assert!(!next.contains("git add --"), "{next}");
}

#[test]
fn read_only_ref_listings_and_cli_help_pass_narrow_steps() {
    let ctx = context("plan");
    for command in [
        "git for-each-ref refs/adlc/",
        "git for-each-ref '--format=%(refname)' refs/heads/",
        "git show-ref",
        "git show-ref --verify refs/heads/main",
        "adlc-next --help",
        "adlc-next help",
        "adlc-next -h",
        "adlc-next --version",
        "adlc-next -V",
    ] {
        assert_eq!(run(&ctx, command), Decision::Allow, "{command}");
    }
}

#[test]
fn issue_command_passes_at_plan() {
    let command = "git status --short | head; git log --oneline -5; git branch --show-current; git worktree list";
    assert_eq!(run(&context("plan"), command), Decision::Allow);
}

#[test]
fn read_only_git_passes_every_ordinary_step() {
    for step in [
        "minimal",
        "plan",
        "questions",
        "plan-approval",
        "test-first",
        "base-proof",
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
        "pull-request",
        "custom",
    ] {
        let ctx = context(step);
        for command in [
            "git status --short | head; git log --oneline -5; git branch --show-current; git worktree list",
            "git worktree list --porcelain -z",
            "git worktree list --verbose",
            "git worktree list --expire=now",
            "git -C . --no-pager worktree list",
            "git status --short",
            "git diff",
            "git log --oneline -5",
            "git show HEAD",
            "git blame -- src/lib.rs",
            "git grep pattern",
            "git ls-files",
            "git rev-parse --show-toplevel",
            "git branch --show-current",
            "git branch --list",
            "git ls-tree HEAD",
            "git rev-list --all",
            "git describe --always",
            "git grep -- -Ohelper",
            "git grep -n -- --help",
            "git diff -- --help",
            "git for-each-ref refs/heads/",
            "git show-ref",
        ] {
            assert_eq!(run(&ctx, command), Decision::Allow, "{step}: {command}");
        }
    }
}

#[test]
fn worktree_writers_and_unknown_forms_stay_guarded_in_narrow_steps() {
    for step in ["plan", "questions", "plan-approval", "test-first", "review"] {
        let ctx = context(step);
        for command in [
            "git worktree add other",
            "git worktree remove other",
            "git worktree move other next",
            "git worktree prune",
            "git worktree lock other",
            "git worktree unlock other",
            "git worktree repair other",
            "git -C . worktree add other",
            "git -C . worktree prune",
            "git worktree",
            "git worktree $ACTION",
            "git worktree list > src/output",
            "git worktree list; git worktree prune",
            "git branch --list --delete old",
            "git branch --delete old",
        ] {
            assert!(
                matches!(run(&ctx, command), Decision::Deny { .. }),
                "{step}: {command}"
            );
        }
    }
}

#[test]
fn planning_git_reads_keep_program_and_directory_guards() {
    for step in ["questions", "plan-approval"] {
        let ctx = context(step);
        for command in [
            "HOME=. git status",
            "git -c core.pager=helper status",
            "git -C .adlc/changes/T-x status",
            "git grep -Ohelper pattern",
            "git grep -nOhelper pattern",
            "git grep -e -- -Ohelper pattern",
            "git grep --open-files-in-pager=helper pattern",
            "git grep --open-files=helper pattern",
            "git worktree list --help",
            "git diff --ext-diff",
            "git diff --out=src/output",
            "git log --textconv",
            "git log --show-signature -1",
            "git log -1 --format='%G?'",
            "git for-each-ref --format='%(signature:grade)' refs/heads",
            "git for-each-ref --sort=signature:grade refs/heads",
            "git grep $OPTIONS pattern",
        ] {
            assert!(
                matches!(run(&ctx, command), Decision::Deny { .. }),
                "{step}: {command}"
            );
        }
    }
}

#[test]
fn command_help_passes_every_step() {
    for step in [
        "minimal",
        "plan",
        "questions",
        "plan-approval",
        "test-first",
        "base-proof",
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
        "pull-request",
        "custom",
    ] {
        let ctx = context(step);
        for command in [
            "adlc-next confirm --help",
            "adlc-next start --help",
            "adlc-next stop --help",
            "adlc-next approve --help",
            "adlc-next update --help",
            "adlc-next settings --help",
        ] {
            assert_eq!(run(&ctx, command), Decision::Allow, "{step}: {command}");
        }
    }
}

#[test]
fn command_help_cannot_hide_an_action() {
    for step in ["plan", "questions", "plan-approval", "base-proof"] {
        let ctx = context(step);
        for command in [
            "adlc-next confirm --help extra",
            "adlc-next $VERB --help",
            "adlc-next confirm --help > src/output",
            "adlc-next approve --chat --help",
            "adlc-next stop --help; adlc-next stop",
            "adlc-next update --help; adlc-next update branch",
        ] {
            assert!(
                matches!(run(&ctx, command), Decision::Deny { .. }),
                "{step}: {command}"
            );
        }
    }
}

#[test]
fn other_cli_and_ref_forms_stay_guarded() {
    let ctx = context("plan");
    for command in [
        "adlc-next stop",
        "adlc-next status",
        "adlc-next help \"$X\"",
        "adlc-next --session x --help",
        "git for-each-ref refs/adlc/ > out.txt",
        "git update-ref refs/heads/x HEAD",
    ] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
}
