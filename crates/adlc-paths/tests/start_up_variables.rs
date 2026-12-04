//! A step that is not broad refuses a variable that changes the code a program loads
//! at start-up, set in front of a runner or any other command (contract section 8,
//! "Start-up variables in steps that are not broad").

use adlc_paths::decide::{Decision, Listed, ListedWord, StepContext, decide, decide_with};
use serde_json::json;

const ROOT: &str = "/work/repo";

fn context(step: &str, may_write: &[&str], frozen: &[&str]) -> StepContext {
    StepContext {
        harness: "claude-code".into(),
        root: ROOT.into(),
        step: step.into(),
        may_write: may_write.iter().map(|p| p.to_string()).collect(),
        frozen: frozen.iter().map(|p| p.to_string()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

/// The steps that are not broad: a narrow scope, frozen files, or both.
fn not_broad() -> Vec<StepContext> {
    vec![
        context("test-first", &["tests/**"], &[]),
        context("build", &["src/**"], &["tests/**"]),
        context("build", &["**"], &["tests/**"]),
        context("static-checks", &["src/**"], &[]),
        context("mutation", &["src/**"], &["tests/**"]),
        context("review", &[".adlc/changes/T-x/**"], &[]),
        context("second-opinion", &[".adlc/changes/T-x/**"], &[]),
    ]
}

fn run(ctx: &StepContext, command: &str) -> Decision {
    decide(ctx, "Bash", &json!({"command": command, "workdir": ROOT}))
}

/// Each command passes without the variable, and is denied with it, in every step
/// that is not broad. The denial names the variable.
fn refused_in_front_of_runners(variables: &[(&str, &str)]) {
    let runners = ["cargo test", "npm test", "cargo clippy"];
    let mut wrong = Vec::new();
    for ctx in not_broad() {
        for runner in runners {
            assert_eq!(
                run(&ctx, runner),
                Decision::Allow,
                "{} {:?}: {runner} should pass on its own",
                ctx.step,
                ctx.may_write
            );
            for (name, value) in variables {
                let command = format!("{name}={value} {runner}");
                match run(&ctx, &command) {
                    Decision::Deny { reason, next } if reason.contains(&format!("`{name}`")) => {
                        assert!(next.contains(name), "{command}: {next}");
                    }
                    other => wrong.push(format!(
                        "{} {:?}: {command}: {other:?}",
                        ctx.step, ctx.may_write
                    )),
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "not refused by name:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn dynamic_loader_variables_are_refused() {
    refused_in_front_of_runners(&[
        ("LD_PRELOAD", "src/e.so"),
        ("LD_LIBRARY_PATH", "src"),
        ("LD_AUDIT", "src/e.so"),
        ("DYLD_INSERT_LIBRARIES", "src/e.dylib"),
        ("DYLD_LIBRARY_PATH", "src"),
        ("GCONV_PATH", "src"),
    ]);
}

#[test]
fn the_program_search_path_is_refused() {
    refused_in_front_of_runners(&[("PATH", "src")]);
}

#[test]
fn shell_start_up_variables_are_refused() {
    refused_in_front_of_runners(&[
        ("BASH_ENV", "src/rc"),
        ("ENV", "src/rc"),
        ("ZDOTDIR", "src"),
        ("SHELLOPTS", "xtrace"),
        ("BASHOPTS", "extglob"),
        ("PROMPT_COMMAND", "true"),
        ("PS4", "x"),
    ]);
}

#[test]
fn interpreter_and_runner_option_variables_are_refused() {
    refused_in_front_of_runners(&[
        ("NODE_OPTIONS", "--require=./src/x.js"),
        ("NODE_PATH", "src"),
        ("npm_config_node_options", "--require=./src/x.js"),
        ("npm_config_script_shell", "src/sh"),
        ("PYTHONPATH", "src"),
        ("PYTHONSTARTUP", "src/x.py"),
        ("PYTHONHOME", "src"),
        ("PYTHONUSERBASE", "src"),
        ("PERL5LIB", "src"),
        ("PERL5OPT", "-Msrc"),
        ("PERLLIB", "src"),
        ("RUBYOPT", "-rsrc/x"),
        ("RUBYLIB", "src"),
        ("JAVA_TOOL_OPTIONS", "-Dx=1"),
        ("_JAVA_OPTIONS", "-Dx=1"),
        ("JDK_JAVA_OPTIONS", "-Dx=1"),
        ("RUSTC_WRAPPER", "src/w"),
        ("RUSTC_WORKSPACE_WRAPPER", "src/w"),
        ("CARGO_BUILD_RUSTC_WRAPPER", "src/w"),
        ("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", "src/w"),
    ]);
}

/// Other spellings that set the variable for a later command count too. Some lines are
/// also denied by an earlier rule, so the test reads the variable that this rule finds
/// as well as the decision.
#[test]
fn other_spellings_are_refused() {
    let ctx = context("build", &["src/**"], &["tests/**"]);
    for (command, name) in [
        ("LD_PRELOAD=src/e.so node src/run.js", "LD_PRELOAD"),
        (
            "NODE_OPTIONS=--require=./src/x.js node tests/run.js",
            "NODE_OPTIONS",
        ),
        ("PYTHONPATH=src pytest", "PYTHONPATH"),
        (
            "RUST_BACKTRACE=1 LD_PRELOAD=src/e.so cargo test",
            "LD_PRELOAD",
        ),
        ("LD_PRELOAD='src/e.so' cargo test", "LD_PRELOAD"),
        ("LD_PRELOAD+=:src/e.so cargo test", "LD_PRELOAD"),
        ("ld_preload=src/e.so cargo test", "ld_preload"),
        ("LD_PRELOAD=src/e.so; cargo test", "LD_PRELOAD"),
        (
            "cargo build && LD_PRELOAD=src/e.so cargo test",
            "LD_PRELOAD",
        ),
        ("env LD_PRELOAD=src/e.so cargo test", "LD_PRELOAD"),
        ("env 'LD_PRELOAD=src/e.so' cargo test", "LD_PRELOAD"),
        (
            "/usr/bin/env NODE_OPTIONS=--require=./src/x.js npm test",
            "NODE_OPTIONS",
        ),
        (
            "export NODE_OPTIONS=--require=./src/x.js; npm test",
            "NODE_OPTIONS",
        ),
        ("export LD_PRELOAD; cargo test", "LD_PRELOAD"),
        ("x=$(LD_PRELOAD=src/e.so cargo test)", "LD_PRELOAD"),
        ("cd src && LD_PRELOAD=e.so cargo test", "LD_PRELOAD"),
    ] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command} was allowed"
        );
        assert_eq!(
            adlc_paths::shell::start_up_assignment(command).map(|(found, _)| found),
            Some(name.to_string()),
            "{command}"
        );
    }
}

/// A line that only this rule refuses names the variable in its reason.
#[test]
fn spellings_that_only_this_rule_refuses_name_the_variable() {
    let ctx = context("build", &["src/**"], &["tests/**"]);
    for (command, name) in [
        (
            "RUST_BACKTRACE=1 LD_PRELOAD=src/e.so cargo test",
            "LD_PRELOAD",
        ),
        ("LD_PRELOAD+=:src/e.so cargo test", "LD_PRELOAD"),
        ("ld_preload=src/e.so cargo test", "ld_preload"),
        (
            "cargo build && LD_PRELOAD=src/e.so cargo test",
            "LD_PRELOAD",
        ),
        ("cd src && LD_PRELOAD=e.so cargo test", "LD_PRELOAD"),
        ("PYTHONPATH=src pytest", "PYTHONPATH"),
    ] {
        match run(&ctx, command) {
            Decision::Deny { reason, .. } => assert!(
                reason.starts_with(&format!("`{name}` is ")) && reason.contains("is not broad"),
                "{command}: {reason}"
            ),
            other => panic!("{command}: {other:?}"),
        }
    }
}

/// Other variables, and words that only name a listed variable, keep their rules.
#[test]
fn other_variables_keep_their_rules() {
    for ctx in not_broad() {
        for command in [
            "RUST_BACKTRACE=1 cargo test",
            "CARGO_TARGET_DIR=target/other cargo test",
            "NODE_ENV=test npm test",
            "cargo test path",
            "cargo test -- --exact env",
        ] {
            assert_eq!(
                run(&ctx, command),
                Decision::Allow,
                "{}: {command}",
                ctx.step
            );
        }
    }
    assert_eq!(
        run(
            &context("review", &[".adlc/changes/T-x/**"], &[]),
            "grep -rn 'LD_PRELOAD=' src"
        ),
        Decision::Allow
    );
}

/// A broad step keeps its current rules.
#[test]
fn a_broad_step_keeps_its_rules() {
    let ctx = context("build", &["**"], &[]);
    for command in [
        "LD_PRELOAD=src/e.so cargo test",
        "NODE_OPTIONS=--require=./src/x.js npm test",
        "BASH_ENV=src/rc cargo test",
        "PYTHONPATH=src pytest",
    ] {
        assert_eq!(run(&ctx, command), Decision::Allow, "{command}");
    }
}

/// A command from the repository's test configuration skips the check.
#[test]
fn a_configured_test_command_skips_the_check() {
    let ctx = context("build", &["src/**"], &["tests/**"]);
    let listed = Listed {
        words: ["LD_LIBRARY_PATH=lib", "cargo", "test"]
            .iter()
            .map(|word| ListedWord::Fixed(word.to_string()))
            .collect(),
        assignments: 1,
        runner_prefix: 0,
        requires_wrapper: false,
    };
    let args = |command: &str| json!({"command": command, "workdir": ROOT});
    assert_eq!(
        decide_with(
            &ctx,
            &[listed],
            "Bash",
            &args("LD_LIBRARY_PATH=lib cargo test")
        ),
        Decision::Allow
    );
    assert!(matches!(
        decide(&ctx, "Bash", &args("LD_LIBRARY_PATH=lib cargo test")),
        Decision::Deny { .. }
    ));
}
