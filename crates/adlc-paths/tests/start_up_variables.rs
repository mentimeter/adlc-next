//! A step that is not broad refuses a variable that changes the code a program loads
//! at start-up, set in front of a runner or any other command (contract section 8,
//! "Start-up variables in steps that are not broad").

use adlc_paths::decide::{Decision, Listed, ListedWord, StepContext, decide, decide_with};
use adlc_paths::shell::start_up_setting;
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

#[test]
fn pytest_option_and_plugin_variables_are_refused() {
    refused_in_front_of_runners(&[
        ("PYTEST_ADDOPTS", "-psrc.x"),
        ("PYTEST_ADDOPTS", "-cother.ini"),
        ("PYTEST_ADDOPTS", "--rootdir=src"),
        ("PYTEST_ADDOPTS", "--override-ini=addopts=-psrc.x"),
        ("PYTEST_ADDOPTS", "--junitxml=tests/out.xml"),
        ("PYTEST_PLUGINS", "src.x"),
        ("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1"),
    ]);
}

#[test]
fn rust_compiler_and_cargo_tool_variables_are_refused() {
    refused_in_front_of_runners(&[
        ("RUSTC", "src/c"),
        ("RUSTDOC", "src/d"),
        ("CARGO_BUILD_RUSTC", "src/c"),
        ("CARGO_BUILD_RUSTDOC", "src/d"),
        ("CARGO_HOST_LINKER", "src/l"),
        ("CARGO_HOME", "src/h"),
        ("RUSTUP_TOOLCHAIN", "src/t"),
        ("RUSTUP_HOME", "src/h"),
        ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER", "src/r"),
        ("CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER", "src/r"),
        ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER", "src/l"),
        ("cargo_target_x86_64_pc_windows_msvc_linker", "src/l"),
    ]);
}

#[test]
fn rust_flags_with_a_linker_or_tool_option_are_refused() {
    refused_in_front_of_runners(&[
        ("RUSTFLAGS", "-Clinker=src/l"),
        ("RUSTFLAGS", "-Clink-arg=src/l.o"),
        ("RUSTFLAGS", "@src/flags"),
        ("RUSTDOCFLAGS", "-Clinker=src/l"),
        ("RUSTDOCFLAGS", "--runtool=src/r"),
        ("CARGO_ENCODED_RUSTFLAGS", "-Clinker=src/l"),
        ("CARGO_ENCODED_RUSTDOCFLAGS", "-Clink-args=src/l.o"),
        ("CARGO_BUILD_RUSTFLAGS", "-Clinker=src/l"),
        ("CARGO_BUILD_RUSTDOCFLAGS", "-Clinker=src/l"),
        ("CARGO_HOST_RUSTFLAGS", "-Clinker=src/l"),
        (
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
            "-Clinker=src/l",
        ),
        ("RUSTFLAGS", "--extern=x=src/libx.rlib"),
        ("RUSTFLAGS", "--sysroot=src/s"),
        ("RUSTFLAGS", "-Lsrc"),
        ("RUSTFLAGS", "-Lnative=src"),
        ("RUSTFLAGS", "-lstatic=x"),
        ("RUSTDOCFLAGS", "--extern=x=src/libx.rlib"),
        ("CARGO_ENCODED_RUSTFLAGS", "-L\u{1f}src"),
        ("CARGO_BUILD_RUSTFLAGS", "-ldylib=x"),
    ]);
}

#[test]
fn c_compiler_variables_are_refused() {
    refused_in_front_of_runners(&[
        ("CC", "src/cc"),
        ("CXX", "src/cxx"),
        ("HOST_CC", "src/cc"),
        ("TARGET_CXX", "src/cxx"),
        ("CC_x86_64_unknown_linux_gnu", "src/cc"),
        ("CXX_aarch64_apple_darwin", "src/cxx"),
    ]);
}

#[test]
fn go_flags_with_a_tool_exec_option_are_refused() {
    refused_in_front_of_runners(&[
        ("GOFLAGS", "-toolexec=src/x"),
        ("GOFLAGS", "-exec=src/x"),
        ("GOFLAGS", "-overlay=src/o.json"),
        ("GOFLAGS", "-ldflags=-extld=src/l"),
    ]);
}

/// The reader names the variable for spellings that earlier rules also deny: a name
/// with `-`, which npm reads as `_`, and a flags variable whose value the line does
/// not show.
#[test]
fn the_reader_names_other_spellings() {
    for (command, name) in [
        (
            "env npm_config_node-options=--require=./src/x.js npm test",
            "npm_config_node-options",
        ),
        (
            "env 'NPM_CONFIG_NODE-OPTIONS=--require=./src/x.js' npm test",
            "NPM_CONFIG_NODE-OPTIONS",
        ),
        (
            "x=$(env npm_config_node-options=--require=./src/x.js npm test)",
            "NPM_CONFIG_NODE-OPTIONS",
        ),
        ("RUSTFLAGS=$F cargo test", "RUSTFLAGS"),
        ("RUSTFLAGS=\"$F\" cargo test", "RUSTFLAGS"),
        ("export RUSTFLAGS; cargo test", "RUSTFLAGS"),
        ("read GOFLAGS; go test ./...", "GOFLAGS"),
        ("x=$(RUSTFLAGS=-Dwarnings cargo test)", "RUSTFLAGS"),
        ("cargo --config \"$C\" test", "--config $C"),
        (
            "env CC_x86_64-unknown-linux-gnu=src/cc cargo test",
            "CC_x86_64-unknown-linux-gnu",
        ),
        ("RUSTFLAGS='-L src' cargo test", "RUSTFLAGS"),
        ("PYTEST_ADDOPTS=\"$O\" pytest", "PYTEST_ADDOPTS"),
        ("PYTEST_ADDOPTS='-q -p src.x' pytest", "PYTEST_ADDOPTS"),
        ("x=$(cargo --config net.offline=true test)", "--config"),
    ] {
        assert_eq!(
            start_up_setting(command).map(|(found, _)| found),
            Some(name.to_string()),
            "{command}"
        );
    }
    for command in [
        "env npm_config_loglevel=silent npm test",
        "RUSTFLAGS=-Dwarnings cargo test",
        "GOFLAGS=-mod=vendor go test ./...",
        "cargo --config net.offline=true test",
    ] {
        assert_eq!(start_up_setting(command), None, "{command}");
    }
}

/// A Cargo `--config` option that can set a wrapper, runner or linker is refused. The
/// denial names the option and its key.
#[test]
fn cargo_config_options_for_a_tool_are_refused() {
    let steps: Vec<_> = not_broad()
        .into_iter()
        .filter(|ctx| run(ctx, "cargo --config net.offline=true test") == Decision::Allow)
        .collect();
    assert!(steps.len() >= 4, "too few steps run a `--config` option");
    for ctx in steps {
        for (command, name) in [
            (
                "cargo --config target.x86_64-unknown-linux-gnu.runner=\"src/r\" test",
                "--config target.x86_64-unknown-linux-gnu.runner",
            ),
            (
                "cargo test --config 'target.\"cfg(unix)\".runner=[\"src/r\"]'",
                "--config target.\"cfg(unix)\".runner",
            ),
            (
                "cargo --config=target.x86_64-unknown-linux-gnu.linker=\"src/l\" test",
                "--config target.x86_64-unknown-linux-gnu.linker",
            ),
            (
                "cargo --config host.linker=\"src/l\" test",
                "--config host.linker",
            ),
            (
                "cargo --config build.rustc-wrapper=\"src/w\" test",
                "--config build.rustc-wrapper",
            ),
            (
                "cargo --config build.rustc-workspace-wrapper=\"src/w\" clippy",
                "--config build.rustc-workspace-wrapper",
            ),
            (
                "cargo --config build.rustc=\"src/c\" test",
                "--config build.rustc",
            ),
            (
                "cargo --config 'build.rustflags=[\"-L\", \"src\"]' test",
                "--config build.rustflags",
            ),
            (
                "cargo --config 'build.rustflags=[\"--extern\", \"x=src/libx.rlib\"]' test",
                "--config build.rustflags",
            ),
            (
                "cargo --config build.rustdoc=\"src/d\" test",
                "--config build.rustdoc",
            ),
            (
                "cargo --config 'build.rustflags=[\"-Clink-arg=src/l.o\"]' test",
                "--config build.rustflags",
            ),
            (
                "cargo --config 'build.rustflags=[\"@src/flags\"]' test",
                "--config build.rustflags",
            ),
            (
                "cargo --config 'target.x86_64-unknown-linux-gnu={runner=\"src/r\"}' test",
                "--config target.x86_64-unknown-linux-gnu",
            ),
            (
                "cargo --config env.LD_PRELOAD=\"src/e.so\" test",
                "--config env.LD_PRELOAD",
            ),
            ("cargo --config src/c.toml test", "--config src/c.toml"),
            (
                "cargo -Zconfig-include --config 'include=\"src/c\"' test",
                "--config include",
            ),
            (
                "cargo --config 'include=[{path=\"src/c\"}]' test",
                "--config include",
            ),
            (
                "cargo --config 'alias.t=[\"test\", \"--config\", \"src/c.toml\"]' t",
                "--config alias.t",
            ),
            (
                "cargo --config 'alias.t=\"test --config=src/c.toml\"' t",
                "--config alias.t",
            ),
            (
                "RUST_BACKTRACE=1 /usr/bin/cargo +stable --config build.rustc-wrapper=\"src/w\" test",
                "--config build.rustc-wrapper",
            ),
        ] {
            match run(&ctx, command) {
                Decision::Deny { reason, next } => {
                    assert!(
                        reason.contains(&format!("`{name}`"))
                            && reason.contains("a Cargo configuration option"),
                        "{}: {command}: {reason}",
                        ctx.step
                    );
                    assert!(next.contains(name), "{command}: {next}");
                }
                other => panic!("{} {:?}: {command}: {other:?}", ctx.step, ctx.may_write),
            }
        }
    }
}

/// Near misses keep their rules: a flags value without a linker or tool option, a
/// Cargo configuration key that sets no tool, and variables with a similar name.
#[test]
fn near_misses_keep_their_rules() {
    for ctx in not_broad() {
        for command in [
            "RUSTFLAGS=-Dwarnings cargo test",
            "RUSTFLAGS='-D warnings' cargo clippy",
            "RUSTFLAGS=--cap-lints=warn cargo test",
            "RUSTFLAGS='-C opt-level=1' cargo test",
            "CFLAGS=-O2 cargo test",
            "CARGO_INCREMENTAL=0 cargo test",
            "RUST_LOG=debug cargo test",
            "RUSTDOCFLAGS=-Dwarnings cargo test",
            "CARGO_ENCODED_RUSTFLAGS=-Dwarnings cargo test",
            "CARGO_TARGET_DIR=target/other cargo test",
            "CARGO_BUILD_JOBS=2 cargo test",
            "RUST_TEST_THREADS=1 cargo test",
            "CARGO_TERM_COLOR=never cargo test",
            "GOFLAGS=-mod=vendor go test ./...",
            "PY_COLORS=0 pytest",
            "PYTEST_ADDOPTS=-q pytest",
            "PYTEST_ADDOPTS='-q --capture=no' pytest",
            "PYTEST_ADDOPTS='-x --tb=short -rA' pytest",
            "npm_config_loglevel=silent npm test",
        ] {
            assert_eq!(
                run(&ctx, command),
                Decision::Allow,
                "{} {:?}: {command}",
                ctx.step,
                ctx.may_write
            );
        }
        if run(&ctx, "cargo --config net.offline=true test") == Decision::Allow {
            for command in [
                "cargo --config profile.dev.debug=0 test",
                "cargo --config 'build.rustflags=[\"-Dwarnings\"]' test",
                "cargo --config 'build.rustflags=[\"--cap-lints\", \"warn\"]' test",
                "cargo test -- --config build.rustc-wrapper=src/w",
            ] {
                assert_eq!(
                    run(&ctx, command),
                    Decision::Allow,
                    "{}: {command}",
                    ctx.step
                );
            }
        }
    }
}

/// Other spellings that set the variable for a later command count too.
#[test]
fn other_spellings_are_refused() {
    let ctx = context("build", &["src/**"], &["tests/**"]);
    for command in [
        "LD_PRELOAD=src/e.so node src/run.js",
        "NODE_OPTIONS=--require=./src/x.js node tests/run.js",
        "PYTHONPATH=src pytest",
        "RUST_BACKTRACE=1 LD_PRELOAD=src/e.so cargo test",
        "LD_PRELOAD='src/e.so' cargo test",
        "LD_PRELOAD+=:src/e.so cargo test",
        "ld_preload=src/e.so cargo test",
        "LD_PRELOAD=src/e.so; cargo test",
        "cargo build && LD_PRELOAD=src/e.so cargo test",
        "env LD_PRELOAD=src/e.so cargo test",
        "env 'LD_PRELOAD=src/e.so' cargo test",
        "/usr/bin/env NODE_OPTIONS=--require=./src/x.js npm test",
        "export NODE_OPTIONS=--require=./src/x.js; npm test",
        "export LD_PRELOAD; cargo test",
        "x=$(LD_PRELOAD=src/e.so cargo test)",
        "cd src && LD_PRELOAD=e.so cargo test",
    ] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command} was allowed"
        );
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
