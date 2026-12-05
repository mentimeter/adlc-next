//! A step that is not broad refuses a write under a Cargo config folder. A Cargo
//! config file can set the wrapper, runner and linker options that the start-up
//! variable check refuses (contract section 8, "Cargo config folders in steps that
//! are not broad").

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::{Value, json};

const ROOT: &str = "/work/repo";

fn context(step: &str, may_write: &[&str], frozen: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: ROOT.into(),
        step: step.into(),
        may_write: may_write.iter().map(|p| p.to_string()).collect(),
        frozen: frozen.iter().map(|p| p.to_string()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

/// The steps that are not broad, each with the folder that it may write.
fn not_broad() -> Vec<(StepContext, &'static str)> {
    vec![
        (context("test-first", &["tests/**"], &[]), "tests"),
        (context("build", &["src/**"], &["tests/**"]), "src"),
        (context("build", &["**"], &["tests/**"]), "src"),
        (context("static-checks", &["src/**"], &[]), "src"),
        (context("mutation", &["src/**"], &["tests/**"]), "src"),
        (
            context("review", &[".adlc/changes/T-x/**"], &[]),
            ".adlc/changes/T-x",
        ),
        (
            context("second-opinion", &[".adlc/changes/T-x/**"], &[]),
            ".adlc/changes/T-x",
        ),
    ]
}

fn shell(command: &str) -> (&'static str, Value) {
    ("bash", json!({"command": command, "workdir": ROOT}))
}

fn refused(ctx: &StepContext, tool: &str, args: &Value) -> bool {
    matches!(
        decide(ctx, tool, args),
        Decision::Deny { reason, next }
            if reason.contains("Cargo config folder") && next.contains("ask the person")
    )
}

/// The calls that write under a `.cargo` folder inside `folder`, in the forms that
/// the guard reads.
fn cargo_config_writes(folder: &str) -> Vec<(&'static str, Value)> {
    let mut calls = vec![
        (
            "write",
            json!({"filePath": format!("{ROOT}/{folder}/.cargo/config.toml"), "content": "[build]\n"}),
        ),
        (
            "write",
            json!({"filePath": format!("{folder}/.cargo/config"), "content": "[build]\n"}),
        ),
        (
            "edit",
            json!({"filePath": format!("{folder}/.cargo/config.toml"), "oldString": "a", "newString": "b"}),
        ),
        (
            "apply_patch",
            json!({"patchText": format!("*** Begin Patch\n*** Add File: {folder}/.cargo/config.toml\n+[build]\n*** End Patch")}),
        ),
    ];
    for command in [
        format!("mkdir -p {folder}/.cargo"),
        format!("printf '[build]' > {folder}/.cargo/config.toml"),
        format!("echo x >> {folder}/.CARGO/Config.toml"),
        format!("touch {folder}/.cargo./config.toml"),
        format!("cp {folder}/a.toml {folder}/.cargo/config.toml"),
        format!("mv {folder}/d {folder}/.cargo"),
        format!("cp -r {folder}/d {folder}/.cargo"),
        format!("ln -s d {folder}/.cargo"),
        format!("ln {folder}/a.toml {folder}/.cargo"),
        format!("cd {folder} && mkdir .cargo"),
        format!("tee {folder}/.cargo/config.toml < {folder}/a.toml"),
    ] {
        calls.push(shell(&command));
    }
    calls
}

#[test]
fn writes_under_a_cargo_folder_are_refused_in_steps_that_are_not_broad() {
    let mut wrong = Vec::new();
    for (ctx, folder) in not_broad() {
        for (tool, args) in cargo_config_writes(folder) {
            if !refused(&ctx, tool, &args) {
                wrong.push(format!(
                    "{} {:?}: {tool} {args}: {:?}",
                    ctx.step,
                    ctx.may_write,
                    decide(&ctx, tool, &args)
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "not refused:\n{}", wrong.join("\n"));
}

#[test]
fn a_hard_link_to_a_cargo_config_file_is_refused() {
    // A hard link shares the file, so a later write through it changes the config.
    for (ctx, folder) in not_broad() {
        let (tool, args) = shell(&format!("ln .cargo/config.toml {folder}/a.toml"));
        assert!(refused(&ctx, tool, &args), "{}: {args}", ctx.step);
    }
}

#[test]
fn short_and_stream_spellings_are_refused() {
    let (ctx, _) = &not_broad()[1];
    for path in [
        "src/CARGO~1/config.toml",
        "src/.cargo::$INDEX_ALLOCATION/config.toml",
        "src/.cargo  /config.toml",
    ] {
        let args = json!({"filePath": path, "content": "x"});
        assert!(refused(ctx, "write", &args), "{path}");
    }
}

#[test]
fn a_broad_step_may_write_a_cargo_config_file() {
    let ctx = context("build", &["**"], &[]);
    for (tool, args) in [
        (
            "write",
            json!({"filePath": ".cargo/config.toml", "content": "[build]\n"}),
        ),
        shell("mkdir -p .cargo"),
    ] {
        assert_eq!(decide(&ctx, tool, &args), Decision::Allow, "{args}");
    }
}

#[test]
fn similar_names_are_not_refused() {
    for (ctx, folder) in not_broad() {
        for path in [
            format!("{folder}/cargo/config.toml"),
            format!("{folder}/.cargo-notes.md"),
            format!("{folder}/x.cargo"),
            format!("{folder}/cargo~x.md"),
        ] {
            let args = json!({"filePath": path, "content": "x"});
            assert_eq!(
                decide(&ctx, "write", &args),
                Decision::Allow,
                "{}: {path}",
                ctx.step
            );
        }
    }
}

#[test]
fn a_frozen_cargo_config_file_keeps_the_frozen_reason() {
    let ctx = context("build", &["**"], &[".cargo/**"]);
    let args = json!({"filePath": ".cargo/config.toml", "content": "x"});
    assert!(matches!(
        decide(&ctx, "write", &args),
        Decision::Deny { reason, .. } if reason.contains("frozen")
    ));
}
