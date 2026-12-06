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

/// A git repository whose `HEAD~1` holds `src/.cargo/config.toml` and whose `HEAD`
/// does not. `src/keep/.cargo/config.toml` is the same in both.
fn history() -> (adlc_conformance::fixture::Scratch, String) {
    let scratch = adlc_conformance::target_scratch!("cargo-config-restore");
    let root = scratch.path.canonicalize().unwrap().join("repo");
    for folder in ["src/.cargo", "src/keep/.cargo", "src/sub", "tests"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    for (file, text) in [
        ("src/.cargo/config.toml", "[build]\n"),
        ("src/keep/.cargo/config.toml", "[term]\n"),
        ("src/a.rs", "a\n"),
        ("src/sub/b.rs", "b\n"),
        ("tests/t.rs", "t\n"),
    ] {
        std::fs::write(root.join(file), text).unwrap();
    }
    let git = |args: &[&str]| {
        if let Err(error) = adlc_conformance::test_env::git_in(&root, args) {
            panic!("git {args:?}: {error}");
        }
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["rm", "-rq", "src/.cargo"]);
    git(&["commit", "-qm", "remove"]);
    let root = root.to_str().unwrap().to_string();
    (scratch, root)
}

fn in_repo(root: &str, step: &str, may_write: &[&str], frozen: &[&str]) -> StepContext {
    StepContext {
        root: root.into(),
        ..context(step, may_write, frozen)
    }
}

fn shell_at(root: &str, command: &str) -> Value {
    json!({"command": command, "workdir": root})
}

#[test]
fn a_restore_that_changes_a_cargo_config_file_is_refused() {
    let (_scratch, root) = history();
    let contexts = [
        in_repo(&root, "build", &["**"], &["tests/**"]),
        in_repo(&root, "build", &["src/**"], &["tests/**"]),
        in_repo(&root, "test-first", &["src/**", "tests/**"], &[]),
    ];
    let mut wrong = Vec::new();
    for ctx in &contexts {
        for command in [
            "git checkout HEAD~1 -- 'src/.carg*'",
            "git checkout HEAD~1 -- 'src/[.]cargo/config.toml'",
            "git checkout HEAD~1 -- 'src/*'",
            "git restore --source=HEAD~1 -- 'src/*.toml'",
            "git restore -s HEAD~1 -- 'src/?cargo'",
            "git checkout HEAD~1 -- src/sub/../.cargo",
            "git restore --source=nothing-here -- src/a.rs",
        ] {
            let decision = decide(ctx, "bash", &shell_at(&root, command));
            if !matches!(&decision, Decision::Deny { reason, .. } if reason.contains("Cargo config file"))
            {
                wrong.push(format!(
                    "{} {:?}: {command}: {decision:?}",
                    ctx.step, ctx.may_write
                ));
            }
        }
    }
    // A parent folder: only a step that may write the folder itself reaches this check.
    let ctx = &contexts[0];
    for command in [
        "git checkout HEAD~1 -- src",
        "git restore --source=HEAD~1 -- src/",
        "git checkout HEAD~1 src",
    ] {
        let decision = decide(ctx, "bash", &shell_at(&root, command));
        if !matches!(&decision, Decision::Deny { reason, .. } if reason.contains("Cargo config file"))
        {
            wrong.push(format!(
                "{} {:?}: {command}: {decision:?}",
                ctx.step, ctx.may_write
            ));
        }
    }
    // A branch switch writes the whole worktree.
    let ctx = in_repo(
        &root,
        "build",
        &["**"],
        &["", ".git", ".git/adlc-next", ".git/adlc-next/**"],
    );
    for command in ["git checkout HEAD~1", "git checkout -b other HEAD~1"] {
        let decision = decide(&ctx, "bash", &shell_at(&root, command));
        if !matches!(&decision, Decision::Deny { reason, .. } if reason.contains("Cargo config file"))
        {
            wrong.push(format!("switch: {command}: {decision:?}"));
        }
    }
    assert_eq!(
        decide(&ctx, "bash", &shell_at(&root, "git checkout HEAD")),
        Decision::Allow
    );
    assert!(wrong.is_empty(), "not refused:\n{}", wrong.join("\n"));
}

#[test]
fn a_restore_that_keeps_cargo_config_files_passes() {
    let (_scratch, root) = history();
    let mut wrong = Vec::new();
    for ctx in [
        in_repo(&root, "build", &["**"], &["tests/**"]),
        in_repo(&root, "build", &["src/**"], &["tests/**"]),
    ] {
        for command in [
            "git checkout HEAD~1 -- src/a.rs",
            "git restore --source=HEAD~1 -- src/sub",
            "git restore src/a.rs",
            "git checkout -- src/a.rs",
            "git checkout HEAD~1 -- src/keep",
            "git restore --source=HEAD~1 -- 'src/sub/*.rs'",
        ] {
            let decision = decide(&ctx, "bash", &shell_at(&root, command));
            if decision != Decision::Allow {
                wrong.push(format!(
                    "{} {:?}: {command}: {decision:?}",
                    ctx.step, ctx.may_write
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "not allowed:\n{}", wrong.join("\n"));
}

#[test]
fn a_broad_step_may_restore_a_cargo_config_file() {
    let (_scratch, root) = history();
    let ctx = in_repo(&root, "build", &["**"], &[]);
    let decision = decide(&ctx, "bash", &shell_at(&root, "git checkout HEAD~1 -- src"));
    assert_eq!(decision, Decision::Allow);
}

#[test]
fn a_plain_cargo_alias_option_passes() {
    for (ctx, _) in not_broad() {
        let (tool, args) = shell("cargo --config net.offline=true test");
        if decide(&ctx, tool, &args) != Decision::Allow {
            continue;
        }
        let (tool, args) = shell("cargo --config 'alias.t=\"test\"' t");
        assert_eq!(decide(&ctx, tool, &args), Decision::Allow, "{}", ctx.step);
    }
}

fn refused_for_cargo(ctx: &StepContext, root: &str, command: &str) -> Option<String> {
    let decision = decide(ctx, "bash", &shell_at(root, command));
    (!matches!(&decision, Decision::Deny { reason, .. } if reason.contains("Cargo config file")))
        .then(|| format!("{} {:?}: {command}: {decision:?}", ctx.step, ctx.may_write))
}

#[cfg(unix)]
#[test]
fn a_linked_git_folder_still_gets_the_restore_check() {
    let (_scratch, root) = history();
    let root_path = std::path::Path::new(&root);
    let moved = root_path.parent().unwrap().join("moved-git");
    std::fs::rename(root_path.join(".git"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, root_path.join(".git")).unwrap();
    let ctx = in_repo(&root, "build", &["**"], &["tests/**"]);
    let mut wrong = Vec::new();
    for command in [
        "git checkout HEAD~1 -- 'src/*'",
        "git restore --source=HEAD~1 -- 'src/?cargo'",
        "git checkout HEAD~1 -- src",
    ] {
        wrong.extend(refused_for_cargo(&ctx, &root, command));
    }
    assert!(wrong.is_empty(), "not refused:\n{}", wrong.join("\n"));
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &shell_at(&root, "git checkout HEAD~1 -- src/a.rs")
        ),
        Decision::Allow
    );
}

#[test]
fn a_restore_inside_a_nested_repository_is_refused() {
    let (_scratch, root) = history();
    let nested = std::path::Path::new(&root).join("src/vendor");
    std::fs::create_dir_all(nested.join(".cargo")).unwrap();
    std::fs::write(nested.join(".cargo/config.toml"), "[build]\n").unwrap();
    std::fs::write(nested.join("lib.rs"), "x\n").unwrap();
    let git = |args: &[&str]| {
        if let Err(error) = adlc_conformance::test_env::git_in(&nested, args) {
            panic!("git {args:?}: {error}");
        }
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["rm", "-rq", ".cargo"]);
    git(&["commit", "-qm", "remove"]);
    let mut wrong = Vec::new();
    for ctx in [
        in_repo(&root, "build", &["**"], &["tests/**"]),
        in_repo(&root, "build", &["src/**"], &["tests/**"]),
    ] {
        for command in [
            "cd src/vendor && git checkout HEAD~1 -- lib.rs",
            "cd src/vendor && git restore --source=HEAD~1 -- 'lib*'",
            "cd src && cd vendor && git checkout HEAD~1 -- lib.rs",
        ] {
            wrong.extend(refused_for_cargo(&ctx, &root, command));
        }
        // The same restore in the outer repository still passes.
        assert_eq!(
            decide(
                &ctx,
                "bash",
                &shell_at(&root, "cd src && git checkout HEAD~1 -- a.rs")
            ),
            Decision::Allow,
            "{} {:?}",
            ctx.step,
            ctx.may_write
        );
    }
    assert!(wrong.is_empty(), "not refused:\n{}", wrong.join("\n"));
}
