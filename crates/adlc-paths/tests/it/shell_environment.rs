//! A narrow step refuses a command that changes which program runs, sets a shell
//! variable from a read, or reaches the network through a redirect (contract section 8).

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context(step: &str) -> StepContext {
    let narrow = matches!(step, "questions" | "plan" | "review");
    StepContext {
        harness: "claude-code".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: if narrow {
            vec![".adlc/changes/T-x/**".into()]
        } else {
            vec!["src/**".into()]
        },
        protected: if narrow {
            vec![]
        } else {
            vec!["tests/**".into()]
        },
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn run(step: &str, command: &str) -> Decision {
    let ctx = context(step);
    decide(
        &ctx,
        "Bash",
        &json!({"command": command, "workdir": ctx.root}),
    )
}

fn denied(steps: &[&str], commands: &[&str]) {
    let mut allowed = Vec::new();
    for step in steps {
        for command in commands {
            if !matches!(run(step, command), Decision::Deny { .. }) {
                allowed.push(format!("{step}: {command}"));
            }
        }
    }
    assert!(allowed.is_empty(), "allowed:\n{}", allowed.join("\n"));
}

#[test]
fn an_assignment_that_chooses_the_program_is_refused() {
    denied(
        &["plan", "review", "build"],
        &[
            "PATH=.adlc/changes/T-x cat Cargo.toml",
            "PATH=.adlc/changes/T-x; cat Cargo.toml",
            "export PATH=.adlc/changes/T-x; cat Cargo.toml",
            "LD_PRELOAD=.adlc/changes/T-x/e.so cat Cargo.toml",
            "LD_LIBRARY_PATH=.adlc/changes/T-x cat Cargo.toml",
            "DYLD_INSERT_LIBRARIES=x.dylib cat Cargo.toml",
            "BASH_ENV=.adlc/changes/T-x/rc cat Cargo.toml",
            "ENV=.adlc/changes/T-x/rc cat Cargo.toml",
            "IFS=/ cat Cargo.toml",
            "RIPGREP_CONFIG_PATH=.adlc/changes/T-x/rc rg main",
            "PERL5LIB=.adlc/changes/T-x cat Cargo.toml",
            "env PATH=.adlc/changes/T-x cat Cargo.toml",
            "PATH+=:.adlc/changes/T-x cat Cargo.toml",
            "GLOBIGNORE=x cat Cargo.toml",
        ],
    );
    for step in ["plan", "review"] {
        assert_eq!(run(step, "FOO=1 cat Cargo.toml"), Decision::Allow, "{step}");
    }
}

#[test]
fn a_printf_format_that_stores_a_count_is_refused() {
    denied(
        &["questions", "plan", "review", "build"],
        &[
            "printf '%n' PATH",
            "printf 'abc%n' zz; cat Cargo.toml",
            "printf '%5n' zz",
            "printf '%ln' PATH",
            "printf '%hhn' PATH",
            "printf \"%'n\" PATH",
            "printf '%-5.2jn' PATH",
            "printf \"%s%n\" a zz",
            "printf $fmt zz",
        ],
    );
    for command in ["printf '%s\\n' done", "printf '100%%n\\n'"] {
        assert_eq!(run("plan", command), Decision::Allow, "{command}");
    }
}

#[test]
fn a_read_redirect_from_a_network_device_is_refused() {
    denied(
        &["questions", "plan", "review", "build"],
        &[
            "cat < /dev/tcp/example.invalid/80",
            "cat < /dev/udp/example.invalid/53",
            "cat 0< /dev/tcp/example.invalid/80",
        ],
    );
    assert_eq!(run("plan", "wc -l < Cargo.toml"), Decision::Allow);
}

#[test]
fn rsync_side_folders_cannot_leave_through_a_file_destination() {
    denied(
        &["build"],
        &[
            "rsync -a --backup-dir=../tests src/main.rs src/b.rs",
            "rsync -a --temp-dir=../tests src/main.rs src/b.rs",
            "rsync -a -T ../tests src/main.rs src/b.rs",
            "rsync -a --backup --backup-dir=../../tests src/a/main.rs src/a/b.rs",
        ],
    );
}

/// The new reasons do not hide a write to a protected file in a broad step.
#[test]
fn a_protected_write_beside_these_forms_is_still_denied_in_a_broad_step() {
    let ctx = StepContext {
        harness: "claude-code".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec!["tests/a.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    let decision = decide(
        &ctx,
        "Bash",
        &json!({"command": "cat < /dev/tcp/example.invalid/80 > tests/a.rs", "workdir": ctx.root}),
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
}

/// Any step may force-create or orphan a branch with `git checkout`. `git switch` with these
/// options is a form that the reader does not accept, so a narrow step denies it.
#[test]
fn a_step_may_force_create_or_orphan_a_branch_with_checkout() {
    for step in ["plan", "review", "build"] {
        for command in [
            "git checkout -B main",
            "git checkout -qB main",
            "git checkout --orphan x",
            "git checkout --orp x",
            "git -C . checkout -B main",
        ] {
            assert_eq!(run(step, command), Decision::Allow, "{step}: {command}");
        }
    }
    denied(
        &["plan", "review", "build"],
        &[
            "git switch -C main",
            "git switch --force-create main",
            "git switch --force-c main",
            "git switch --orphan x",
        ],
    );
    assert_eq!(run("build", "git checkout -b feature"), Decision::Allow);
    // A step that may write the whole worktree keeps its rules.
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec!["tests/**".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    let broad = decide(
        &ctx,
        "bash",
        &json!({"command": "git checkout -B feat && echo x > src/a.rs"}),
    );
    assert_eq!(broad, Decision::Allow);
}

/// Only the option that names an output file is refused, in each spelling.
#[test]
fn git_output_file_option_is_read_by_its_name() {
    denied(
        &["plan", "review"],
        &[
            "git diff --output=tests/a.rs HEAD",
            "git diff --output tests/a.rs HEAD",
            "git diff --out=tests/a.rs HEAD",
            "git log --outp=tests/a.rs -1",
        ],
    );
    for command in [
        "git diff --output-indicator-new=x HEAD",
        "git diff --output-indicator-old=x --output-indicator-context=y HEAD",
    ] {
        assert_eq!(run("review", command), Decision::Allow, "{command}");
    }
}

/// A `PATH` prefix may add only absolute folders that exist outside the worktree, the `.git`
/// folder, the notes folder and the temporary folders. The guard then decides the command after
/// it (contract section 8, "A `PATH` prefix").
#[cfg(unix)]
#[test]
fn a_path_prefix_adds_only_outside_folders() {
    // Outside the temporary folders, so that only the rule under test refuses a row.
    let scratch = adlc_conformance::target_scratch!("path-prefix");
    let base = scratch.path.canonicalize().unwrap();
    let root = base.join("repo");
    let notes = base.join("notes");
    for folder in [
        root.join("bin"),
        root.join(".git/adlc-next/runs/T-x"),
        notes.clone(),
    ] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let (root, notes) = (
        root.to_str().unwrap().to_owned(),
        notes.to_str().unwrap().to_owned(),
    );
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.clone(),
        step: "test-first".into(),
        may_write: vec!["**/*.test.ts".into()],
        protected: vec![],
        harness_owned: vec![],
        scratchpad: Some(notes.clone()),
    };
    let commit = "git commit -m x -- a.test.ts";
    // A program folder outside the repository and the temporary folders.
    let tools = "/usr/bin";
    // scratch: allow: the row names the temporary folder; it makes no test folder.
    let temp = std::env::temp_dir().canonicalize().unwrap();
    let temp = temp.display();
    // Name, command, allowed, whether a refusal names the `PATH` rule.
    for (name, command, allowed, rule) in [
        (
            "outside folder",
            format!("PATH={tools}:$PATH {commit}"),
            true,
            false,
        ),
        (
            "env form",
            format!("env PATH={tools}:$PATH {commit}"),
            true,
            false,
        ),
        (
            "quoted braces",
            format!("PATH=\"{tools}:${{PATH}}\" {commit}"),
            true,
            false,
        ),
        (
            "two folders",
            format!("PATH={tools}:/usr/sbin:$PATH {commit}"),
            true,
            false,
        ),
        (
            "relative",
            format!("PATH=./bin:$PATH {commit}"),
            false,
            true,
        ),
        (
            "env relative",
            format!("env PATH=./bin:$PATH {commit}"),
            false,
            true,
        ),
        (
            "temporary folder",
            format!("PATH={temp}:$PATH {commit}"),
            false,
            true,
        ),
        (
            "in the worktree",
            format!("PATH={root}/bin:$PATH {commit}"),
            false,
            true,
        ),
        (
            "in the run folder",
            format!("PATH={root}/.git/adlc-next/runs/T-x:$PATH {commit}"),
            false,
            true,
        ),
        (
            "in the notes folder",
            format!("PATH={notes}:$PATH {commit}"),
            false,
            true,
        ),
        (
            "missing folder",
            format!("PATH={tools}/missing:$PATH {commit}"),
            false,
            true,
        ),
        (
            "home folder",
            format!("PATH=~/bin:$PATH {commit}"),
            false,
            true,
        ),
        (
            "parent part",
            format!("PATH={tools}/..:$PATH {commit}"),
            false,
            true,
        ),
        (
            "not a prefix",
            format!("PATH={tools} {commit}"),
            false,
            true,
        ),
        (
            "for the whole shell",
            format!("PATH={tools}:$PATH; {commit}"),
            false,
            true,
        ),
        (
            "no-verify after a prefix",
            format!("PATH={tools}:$PATH git commit --no-verify -m x -- a.test.ts"),
            false,
            false,
        ),
        (
            "no-verify",
            "git commit --no-verify -m x -- a.test.ts".into(),
            false,
            false,
        ),
        (
            "outside the step",
            format!("PATH={tools}:$PATH git commit -m x -- src/a.ts"),
            false,
            false,
        ),
    ] {
        let decision = decide(&ctx, "bash", &json!({"command": command, "workdir": root}));
        match decision {
            Decision::Allow | Decision::AllowWithWarning { .. } => {
                assert!(allowed, "{name}: {command} must be refused")
            }
            Decision::Deny { reason, next } => {
                assert!(!allowed, "{name}: {command} must pass: {reason}");
                assert_eq!(
                    reason.contains("A `PATH` prefix may only add"),
                    rule,
                    "{name}: {reason}"
                );
                if rule {
                    assert!(
                        next.contains("PATH=/opt/homebrew/bin:$PATH"),
                        "{name}: {next}"
                    );
                }
            }
        }
    }
}

/// A commit never skips the repository's hooks, in any step (contract section 8, "Commit
/// hooks").
#[test]
fn a_commit_never_skips_the_hooks() {
    // Command, whether it skips the hooks.
    for (command, skips) in [
        ("git commit --no-verify -m x -- src/a.rs", true),
        ("git commit -n -m x -- src/a.rs", true),
        ("git commit -nm x -- src/a.rs", true),
        ("git commit -anm x", true),
        ("git commit --no-ver -m x -- src/a.rs", true),
        ("git -C . commit --no-verify -m x", true),
        (
            "git add -- src/a.rs && git commit --no-verify -m x -- src/a.rs",
            true,
        ),
        (
            "PATH=/usr/bin:$PATH git commit --no-verify -m x -- src/a.rs",
            true,
        ),
        ("git commit -m x -- src/a.rs", false),
        ("git commit -m -n -- src/a.rs", false),
        ("git commit -m x --no-edit -- src/a.rs", false),
        ("git log -n 3", false),
    ] {
        for step in ["build", "minimal", "mutation"] {
            let mut ctx = context(step);
            ctx.may_write = vec!["**".into()];
            ctx.protected = vec![];
            let decision = decide(
                &ctx,
                "bash",
                &json!({"command": command, "workdir": ctx.root}),
            );
            match decision {
                Decision::Deny { reason, next } if skips => {
                    assert!(
                        reason.contains("commit hooks"),
                        "{step}: {command}: {reason}"
                    );
                    assert!(
                        next.contains("PATH=/opt/homebrew/bin:$PATH"),
                        "{step}: {next}"
                    );
                }
                Decision::Deny { reason, .. } => {
                    assert!(
                        !reason.contains("commit hooks"),
                        "{step}: {command}: {reason}"
                    )
                }
                Decision::Allow | Decision::AllowWithWarning { .. } => {
                    assert!(!skips, "{step}: {command} must be refused")
                }
            }
        }
    }
}
