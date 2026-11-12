//! Transfer backups are writes, including when their names look like tests.
#![cfg(unix)]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use adlc_paths::shell::{ShellTargets, targets};
use serde_json::json;
use std::{fs, path::Path};

fn repo() -> Scratch {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "backups").unwrap();
    for dir in ["repo/src/a", "repo/tests/unit"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    for file in [
        "src/a.rs",
        "src/lib.rs",
        "src/b.rs",
        "src/a/fee_test",
        "src/-b",
        "tests/unit/fee",
        "tests/unit/fee_test.rs",
    ] {
        fs::write(scratch.path.join("repo").join(file), "").unwrap();
    }
    scratch
}

fn context(scratch: &Scratch) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into(), "tests/**".into()],
        frozen: vec!["tests/unit/fee_test.rs".into()],
        harness_owned: vec![],
    }
}

fn denied(decision: Decision) -> (String, String) {
    match decision {
        Decision::Deny { reason, next } => {
            assert!(!reason.is_empty() && !next.is_empty());
            (reason, next)
        }
        Decision::Allow => panic!("the backup write must be denied"),
    }
}

fn frozen(ctx: &StepContext, command: &str) {
    let (reason, _) = denied(decide(ctx, "bash", &json!({"command": command})));
    assert!(reason.contains("frozen"), "{command}: {reason}");
}

fn unknown(command: &str) {
    assert!(
        matches!(targets(command, None), ShellTargets::Unknown { why } if !why.is_empty()),
        "{command}"
    );
}

#[test]
fn explicit_suffix_cannot_write_a_frozen_backup() {
    let scratch = repo();
    let ctx = context(&scratch);
    for program in ["cp", "mv", "install"] {
        for suffix in [
            "-S _test.rs",
            "-S_test.rs",
            "--suffix=_test.rs",
            "--suffix _test.rs",
        ] {
            frozen(&ctx, &format!("{program} {suffix} src/a.rs tests/unit/fee"));
        }
    }
}

#[test]
fn backup_paths_follow_directory_and_ambiguous_destination_forms() {
    let scratch = repo();
    let ctx = context(&scratch);
    for program in ["cp", "mv", "install"] {
        for args in [
            "-S .rs -t tests/unit src/a/fee_test",
            "-S .rs -ttests/unit src/a/fee_test",
            "-S .rs --target-directory=tests/unit src/a/fee_test",
            "-S .rs src/a/fee_test tests/unit/",
            "-S .rs src/a/fee_test tests/unit",
        ] {
            frozen(&ctx, &format!("{program} {args}"));
        }
    }
    match targets("cp -S .rs src/a/fee_test tests/unit", None) {
        ShellTargets::Known(paths) => {
            assert!(paths.iter().any(|path| path.raw == "tests/unit.rs"));
            assert!(
                paths
                    .iter()
                    .any(|path| path.raw == "tests/unit/fee_test.rs")
            );
        }
        ShellTargets::Unknown { why } => panic!("the backup paths are known: {why}"),
    }
}

#[test]
fn default_simple_backup_suffix_is_checked() {
    let scratch = repo();
    let mut ctx = context(&scratch);
    ctx.frozen = vec!["src/b.rs~".into()];
    for program in ["cp", "mv", "install"] {
        for flag in ["-b", "--backup", "--backup=simple", "--backup=never"] {
            frozen(&ctx, &format!("{program} {flag} src/a.rs src/b.rs"));
        }
    }
}

#[test]
fn numbered_and_existing_backup_names_are_unknown() {
    let scratch = repo();
    let ctx = context(&scratch);
    for program in ["cp", "mv", "install"] {
        for control in ["numbered", "t", "existing", "nil"] {
            let command = format!("{program} --backup={control} src/a.rs src/b.rs");
            unknown(&command);
            denied(decide(&ctx, "bash", &json!({"command": command})));
        }
    }
}

#[test]
fn backup_environment_assignments_make_the_whole_line_unknown() {
    for command in [
        "SIMPLE_BACKUP_SUFFIX=.rs cp -b src/a.rs src/b.rs",
        "VERSION_CONTROL=numbered cp -b src/a.rs src/b.rs",
        "SIMPLE_BACKUP_SUFFIX=.rs; cp -b src/a.rs src/b.rs",
        "cp -b src/a.rs src/b.rs; VERSION_CONTROL=numbered",
        "export VERSION_CONTROL=numbered; cp -b src/a.rs src/b.rs",
        "SIMPLE_BACKUP_SUFFIX='.rs' cp -b src/a.rs src/b.rs",
    ] {
        unknown(command);
    }
}

#[test]
fn safe_known_backup_suffix_stays_allowed() {
    let scratch = repo();
    let mut ctx = context(&scratch);
    for patterns in [
        vec!["src/**".into(), "tests/**".into()],
        vec!["src/**".into()],
    ] {
        ctx.may_write = patterns;
        for program in ["cp", "mv", "install"] {
            for suffix in ["-S .orig", "-S.orig", "--suffix=.orig", "--suffix .orig"] {
                let command = format!("{program} {suffix} src/a.rs src/b.rs");
                assert_eq!(
                    decide(&ctx, "bash", &json!({"command": command})),
                    Decision::Allow,
                    "{command}"
                );
            }
        }
    }
}

#[test]
fn slash_in_suffix_uses_the_default_backup_name_or_is_unknown() {
    let scratch = repo();
    let mut ctx = context(&scratch);
    ctx.frozen = vec!["src/b.rs~".into()];
    denied(decide(
        &ctx,
        "bash",
        &json!({"command":"cp -S nested/suffix src/a.rs src/b.rs"}),
    ));
}

#[test]
fn backup_names_in_content_and_flags_after_option_end_are_not_options() {
    let scratch = repo();
    let mut ctx = context(&scratch);
    ctx.frozen = vec!["src/b.rs~".into()];
    for command in [
        "echo 'SIMPLE_BACKUP_SUFFIX=.rs' && cp src/a.rs src/b.rs",
        "echo 'VERSION_CONTROL=numbered' && cp src/a.rs src/b.rs",
        "cp -- src/-b src/b.rs",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn compare_install_does_not_move_its_destination_parent() {
    let scratch = repo();
    let ctx = context(&scratch);
    for flag in ["-C", "-Cv", "-cC", "--compare", "--debug"] {
        let command =
            format!("mkdir -p src/d && ln -s ../lib.rs src/d/l && install {flag} src/a.rs src/d/");
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{flag}"
        );
    }
}

#[test]
fn backup_write_cannot_go_through_another_new_link() {
    let scratch = repo();
    let ctx = context(&scratch);
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"ln -s lib.rs src/b.rs.orig && cp -S .orig src/a.rs src/b.rs"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn backing_up_a_folder_cannot_carry_a_new_link() {
    let scratch = repo();
    let ctx = context(&scratch);
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"mkdir -p src/b && ln -s ../lib.rs src/b/l && mv -T -S .orig src/a src/b"}),
    ));
    assert!(
        next.contains("Make the link after the move or copy"),
        "{next}"
    );
}

#[test]
fn backups_with_uncertain_options_are_unknown() {
    for command in [
        "cp -y -S .orig src/a.rs src/b.rs",
        "mv --targ=src -b src/a.rs",
        "install -y --suffix=.orig src/a.rs src/b.rs",
        "cp --back=simple src/a.rs src/b.rs",
        "cp --suff=.orig src/a.rs src/b.rs",
    ] {
        unknown(command);
    }
}

#[test]
fn disabled_backup_controls_do_not_add_backup_writes() {
    let scratch = repo();
    let mut ctx = context(&scratch);
    ctx.frozen = vec!["src/b.rs~".into(), "src/b.rs.orig".into()];
    for program in ["cp", "mv", "install"] {
        for flags in [
            "--backup=none",
            "--backup=off",
            "--backup=none -S .orig",
            "-S .orig --backup=off",
        ] {
            let command = format!("{program} {flags} src/a.rs src/b.rs");
            assert_eq!(
                decide(&ctx, "bash", &json!({"command":command})),
                Decision::Allow,
                "{command}"
            );
        }
    }
}
