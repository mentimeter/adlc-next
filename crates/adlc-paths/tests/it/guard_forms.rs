use crate::table::{DENY, Want, expect, next, report};
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context(step: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: vec![".adlc/changes/T-x/**".into()],
        protected: vec![],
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

const EVERY_STEP: &[&str] = &[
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
];

/// Groups of commands, the steps they run in, and the decision each one needs.
/// Every step may write only `.adlc/changes/T-x/**`.
const ROWS: &[(&str, &[&str], &[&str], Want)] = &[
    (
        "the commit form that planning names passes",
        &["plan", "plan-approval"],
        &[
            "git add -- .adlc/changes/T-x",
            "git commit -m \"Plan files\" -- .adlc/changes/T-x",
            "git add -- .adlc/changes/T-x/spec.md .adlc/changes/T-x/ticket.json",
        ],
        Want::Allow,
    ),
    (
        "a list of scoped commit forms passes",
        &["plan", "questions", "plan-approval", "test-first"],
        &["git add -- .adlc/changes/T-x && git commit -m x -- .adlc/changes/T-x"],
        Want::Allow,
    ),
    (
        "other commit forms get the accepted form",
        &["plan", "questions", "plan-approval", "test-first"],
        &[
            "git add .adlc/changes/T-x/spec.md .adlc/changes/T-x/ticket.json",
            "git commit -am x",
            "git -c core.hooksPath=/dev/null add .adlc/changes/T-x",
        ],
        next(&[
            "`git add -- <paths>`",
            "`git commit -m \"<message>\" -- <paths>`",
        ]),
    ),
    (
        "read-only ref listings and CLI help pass narrow steps",
        &["plan"],
        &[
            "git for-each-ref refs/adlc/",
            "git for-each-ref '--format=%(refname)' refs/heads/",
            "git show-ref",
            "git show-ref --verify refs/heads/main",
            "adlc-next --help",
            "adlc-next help",
            "adlc-next -h",
            "adlc-next --version",
            "adlc-next -V",
        ],
        Want::Allow,
    ),
    (
        "read-only git passes every ordinary step",
        EVERY_STEP,
        &[
            // The command that an issue names, at every step including plan.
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
            "git merge-base HEAD origin/main",
            "git merge-base --is-ancestor a b",
        ],
        Want::Allow,
    ),
    (
        "for loops over plain words run their body commands",
        &["test-first", "base-proof", "build", "mutation"],
        &[
            "for i in 1 2 3; do cargo test --test it -- filter; done",
            "for i in 1 2 3; do echo hi; done",
        ],
        Want::Allow,
    ),
    (
        "for loops whose body writes outside the write list stay denied",
        &["test-first"],
        &[
            "for i in 1 2 3; do touch src/out; done",
            "for i in $list; do touch src/out; done",
        ],
        DENY,
    ),
    (
        "worktree writers and unknown forms stay guarded in narrow steps",
        &["plan", "questions", "plan-approval", "test-first", "review"],
        &[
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
        ],
        DENY,
    ),
    (
        "planning git reads keep program and folder guards",
        &["questions", "plan-approval"],
        &[
            "git -c core.pager=helper status",
            "git grep -Ohelper pattern",
            "git grep -nOhelper pattern",
            "git grep --open-files-in-pager=helper pattern",
            "git grep --open-files=helper pattern",
            "git diff --out=src/output",
        ],
        DENY,
    ),
    (
        "planning git reads follow the rules of every other step",
        &["questions", "plan-approval"],
        &[
            "HOME=. git status",
            "git -C ../T-x status",
            "git grep -e -- -Ohelper pattern",
            "git worktree list --help",
            "git diff --ext-diff",
            "git log --textconv",
            "git log --show-signature -1",
            "git log -1 --format='%G?'",
            "git for-each-ref --format='%(signature:grade)' refs/heads",
            "git for-each-ref --sort=signature:grade refs/heads",
            "git grep $OPTIONS pattern",
        ],
        Want::Allow,
    ),
    (
        "command help passes every step",
        EVERY_STEP,
        &[
            "adlc-next confirm --help",
            "adlc-next start --help",
            "adlc-next stop --help",
            "adlc-next approve --help",
            "adlc-next update --help",
            "adlc-next settings --help",
        ],
        Want::Allow,
    ),
    (
        "command help cannot hide an action",
        &["plan", "questions", "plan-approval", "base-proof"],
        &[
            "adlc-next $VERB --help",
            "adlc-next confirm --help > src/output",
            "adlc-next approve --chat --help",
            "adlc-next stop --help; adlc-next stop",
        ],
        DENY,
    ),
    (
        "every verb outside the owner's runs, with or without help",
        &["plan", "questions", "plan-approval", "base-proof"],
        &[
            "adlc-next confirm --help extra",
            "adlc-next update --help; adlc-next update branch",
            "adlc-next doctor",
            "adlc-next help \"$X\"",
            "adlc-next --session x --help",
            "adlc-next report",
        ],
        Want::Allow,
    ),
    (
        "other CLI and ref forms stay guarded",
        &["plan"],
        &[
            "adlc-next stop",
            "git for-each-ref refs/adlc/ > out.txt",
            "git update-ref refs/heads/x HEAD",
        ],
        DENY,
    ),
];

#[test]
fn git_and_cli_forms_get_the_right_decision_in_each_step() {
    let mut failures = Vec::new();
    for (group, steps, commands, want) in ROWS {
        for step in *steps {
            let ctx = context(step);
            for command in *commands {
                expect(
                    &mut failures,
                    format!("{group}: {step}: {command}"),
                    run(&ctx, command),
                    *want,
                );
            }
        }
    }
    report(failures);
}

/// Each row: step, write list, command, and whether the command passes.
#[test]
fn for_loops_run_their_body_commands_with_the_step_write_list() {
    for (step, may_write, command, allowed) in [
        (
            "test-first",
            &["tests/**"][..],
            "for i in 1 2 3; do cargo nextest run -p package filter; done",
            true,
        ),
        (
            "base-proof",
            &["tests/**"][..],
            "for i in 1 2 3; do cargo nextest run -p package filter; done",
            true,
        ),
        (
            "test-first",
            &["tests/**"][..],
            "for i in 1 2 3; do touch src/out; done",
            false,
        ),
        (
            "test-first",
            &["tests/**"][..],
            "for i in $list; do touch src/out; done",
            false,
        ),
    ] {
        let mut ctx = context(step);
        ctx.may_write = may_write.iter().map(|path| (*path).to_string()).collect();
        let decision = run(&ctx, command);
        assert_eq!(
            decision == Decision::Allow,
            allowed,
            "{step}: {command}: {decision:?}"
        );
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
