//! Regression cases for link parsing and paths moved in the same command.
#![cfg(unix)]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use adlc_paths::shell::read;
use serde_json::json;
use std::{fs, os::unix::fs::symlink, path::Path};

fn repo() -> Scratch {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "links-review").unwrap();
    for dir in ["repo/src", "repo/tests/unit", "outside"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    for file in ["repo/tests/unit/fee_test.rs", "outside/secret"] {
        fs::write(scratch.path.join(file), "").unwrap();
    }
    scratch
}

fn context(scratch: &Scratch, broad: bool) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "build".into(),
        may_write: if broad {
            vec!["**".into()]
        } else {
            vec!["src/**".into(), "tests/**".into()]
        },
        frozen: if broad {
            vec![]
        } else {
            vec!["tests/unit/fee_test.rs".into()]
        },
        harness_owned: vec![],
    }
}

fn denied(decision: Decision) -> (String, String) {
    match decision {
        Decision::Deny { reason, next } => {
            assert!(!reason.is_empty() && !next.is_empty());
            (reason, next)
        }
        Decision::Allow => panic!("the link command must be denied"),
    }
}

#[test]
fn unreadable_link_options_are_denied_in_broad_steps() {
    let scratch = repo();
    let ctx = context(&scratch, true);
    for command in [
        "cp -al ../outside x && echo hi > x/secret".to_string(),
        "ln -b ../outside/secret h && echo hi > h".into(),
        "ln --sym ../outside x && echo hi > x/secret".into(),
        "ln --target=. ../outside/secret && echo hi > secret".into(),
        format!("cp -as {}/../outside x && echo hi > x/secret", ctx.root),
        "cp -lp ../outside/secret h && echo hi > h".into(),
        "ln --backup=numbered src/a src/b".into(),
        "ln --suffix=.old src/a src/b".into(),
        "ln -S .old src/a src/b".into(),
        "ln --unknown src/a src/b".into(),
        "custom-helper && ln -b src/a src/b".into(),
    ] {
        let (_, next) = denied(decide(&ctx, "bash", &json!({"command":command})));
        assert!(
            next.to_ascii_lowercase().contains("separately"),
            "{command}: {next}"
        );
    }
}

#[test]
fn explicit_dot_link_targets_are_read_and_checked() {
    let scratch = repo();
    let mut ctx = context(&scratch, false);
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen.clear();
    let line = read("ln -s . src/here", None).unwrap();
    let place = &line.commands[0].links[0].places[0];
    assert_eq!(place.path.raw, "src/here");
    assert_eq!(place.target.raw, ".");
    assert_eq!(place.target.cwd.as_deref(), Some("src"));
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":"ln -s . src/here"})),
        Decision::Allow
    );
    let broad = context(&scratch, true);
    for command in [
        "ln -s .. up",
        "ln -s .. up && echo hi > up/outside/secret",
        "ln -s . here && echo hi > here/../outside/secret",
    ] {
        denied(decide(&broad, "bash", &json!({"command":command})));
    }
}

#[test]
fn moving_a_new_links_parent_is_denied() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"mkdir -p src/a && ln -s ../../tests/unit src/a/t && mv src/a src/b && echo x > src/b/t/fee_test.rs"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn moving_an_ancestor_can_change_a_relative_link_target() {
    let scratch = repo();
    let mut ctx = context(&scratch, false);
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen.clear();
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"mkdir -p src/a/b/c && ln -s ../../../x src/a/b/c/up && mv src/a/b/c src/m && echo hi > src/m/up"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn copying_a_new_links_parent_is_denied() {
    let scratch = repo();
    let mut ctx = context(&scratch, false);
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen.clear();
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"mkdir -p src/a/b/c && ln -s ../../../x src/a/b/c/up && cp -r src/a/b/c src/m && echo hi > src/m/up"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn other_source_operands_cannot_carry_new_links() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    for command in [
        "ln -s a src/d/l && install src/d src/e",
        "ln -s a src/d/l && git mv src/d src/e",
    ] {
        let (_, next) = denied(decide(&ctx, "bash", &json!({"command":command})));
        assert!(next.contains("separately"), "{next}");
    }
}

#[test]
fn mkdir_of_a_new_links_parent_stays_allowed() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"mkdir -p src/a && ln -s lib.rs src/a/alias.rs"})
        ),
        Decision::Allow
    );
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"ln -s a src/d/l && cp src/other src/elsewhere"})
        ),
        Decision::Allow
    );
}

#[test]
fn new_link_matching_ignores_case() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"ln -s ../tests/unit src/T && echo x > src/t/fee_test.rs"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn new_link_matching_ignores_case_in_workdir() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    let (_, next) = denied(decide(
        &ctx,
        "shell",
        &json!({"command":"ln -s ../tests/unit T && echo x > t/fee_test.rs", "workdir":"src"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn abbreviated_copy_link_options_do_not_become_plain_copies() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    for flag in ["--sym", "--symbolic", "--symbolic-l", "--lin"] {
        let command = format!(
            "cp -r {flag} {}/tests/unit src/t && echo x > src/t/fee_test.rs",
            ctx.root
        );
        let (_, next) = denied(decide(&ctx, "bash", &json!({"command":command})));
        assert!(next.contains("separately"), "{flag}: {next}");
    }
}

#[test]
fn unreadable_long_link_options_fail_closed_without_a_write() {
    let scratch = repo();
    let ctx = context(&scratch, true);
    for command in [
        "cp --sym src/a src/b",
        "cp --lin src/a src/b",
        "ln --tar=src src/a",
        "ln --no-t src/a src/b",
        "ln --rel -s src/a src/b",
        "ln --fo src/a src/b",
        "ln --no-d src/a src/b",
    ] {
        // Reading an abbreviation or refusing it are both safe. Never call it
        // an unknown broad-step command and allow it without checking paths.
        let outside = command.replace("src/a", "../outside/secret");
        denied(decide(&ctx, "bash", &json!({"command":outside})));
    }
}

#[test]
fn disk_alias_of_a_moved_links_parent_is_denied() {
    let scratch = repo();
    fs::create_dir_all(scratch.path.join("repo/src/a")).unwrap();
    symlink("a", scratch.path.join("repo/src/alias")).unwrap();
    let ctx = context(&scratch, false);
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"ln -s lib.rs src/a/l && mv src/alias src/b"}),
    ));
    assert!(next.contains("separately"), "{next}");
}
#[test]
fn hard_link_copy_cannot_carry_a_new_symlink() {
    let scratch = repo();
    let ctx = context(&scratch, false);
    for flag in ["-rl", "--link -r"] {
        let command = format!(
            "mkdir -p src/a && ln -s ../../tests/unit src/a/t && cp {flag} src/a src/b && echo x > src/b/t/fee_test.rs"
        );
        let (_, next) = denied(decide(&ctx, "bash", &json!({"command":command})));
        assert!(next.contains("separately"), "{next}");
    }
}
fn transfer_repo() -> Scratch {
    let scratch = repo();
    for dir in ["repo/src/a", "repo/src/copies"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    for file in [
        "repo/src/a.rs",
        "repo/src/a/lib.rs",
        "repo/src/lib.rs",
        "repo/src/x",
    ] {
        fs::write(scratch.path.join(file), "").unwrap();
    }
    scratch
}

fn unicode_alias_denied(link: &str, alias: &str) {
    let scratch = repo();
    let ctx = context(&scratch, false);
    let command = format!("ln -s ../tests/unit src/{link} && echo x > src/{alias}/fee_test.rs");
    let (_, next) = denied(decide(&ctx, "bash", &json!({"command":command})));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn new_links_match_unicode_case_aliases() {
    unicode_alias_denied("Ä", "ä");
}

#[test]
fn new_links_match_unicode_normalization_aliases() {
    unicode_alias_denied("é", "e\u{301}");
}

#[test]
fn new_links_match_kelvin_sign_aliases() {
    unicode_alias_denied("K", "k");
}

#[test]
fn new_links_match_sharp_s_aliases() {
    unicode_alias_denied("ẞ", "ß");
}

#[test]
fn non_ascii_segments_are_conservative_without_matching_other_segments() {
    unicode_alias_denied("Ä", "different");
    unicode_alias_denied("different", "Ä");
    let scratch = repo();
    let ctx = context(&scratch, false);
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"ln -s a src/d/Ä && echo x > src/other/a"})
        ),
        Decision::Allow
    );
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"ln -s a src/link && echo x > src/linked/a"})
        ),
        Decision::Allow
    );
}

#[test]
fn transfer_sources_match_unicode_parent_aliases() {
    let scratch = repo();
    let ctx = context(&scratch, true);
    let (_, next) = denied(decide(
        &ctx,
        "bash",
        &json!({"command":"mkdir -p src/Ä/b/c && ln -s ../../../../outside src/Ä/b/c/up && mv src/ä src/m"}),
    ));
    assert!(next.contains("separately"), "{next}");
}

#[test]
fn symbolic_file_copy_does_not_carry_its_own_destination() {
    let scratch = transfer_repo();
    let mut ctx = context(&scratch, false);
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen.clear();
    for flag in ["-s", "--symbolic-link"] {
        let command = format!("cp {flag} {}/src/a.rs src/s.rs", ctx.root);
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{flag}"
        );
    }
}

#[test]
fn recursive_symbolic_copy_does_not_carry_its_own_links() {
    let scratch = transfer_repo();
    let ctx = context(&scratch, false);
    let command = format!("cp -rs {}/src/a src/s", ctx.root);
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":command})),
        Decision::Allow
    );
    let command = format!(
        "cp -s -t src/copies {}/src/a.rs {}/src/lib.rs",
        ctx.root, ctx.root
    );
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":command})),
        Decision::Allow
    );
}

#[test]
fn moving_to_a_later_links_parent_stays_allowed() {
    let scratch = transfer_repo();
    let ctx = context(&scratch, false);
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"mv src/a src/b && ln -s lib.rs src/b/alias.rs"})
        ),
        Decision::Allow
    );
}

#[test]
fn copying_to_a_later_links_parent_stays_allowed() {
    let scratch = transfer_repo();
    let ctx = context(&scratch, false);
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"cp -r src/a src/b && ln -s ../lib.rs src/b/alias.rs"})
        ),
        Decision::Allow
    );
}

#[test]
fn install_directory_has_no_transfer_source() {
    let scratch = transfer_repo();
    let ctx = context(&scratch, false);
    for command in [
        "install -d src/n && ln -s ../lib.rs src/n/alias.rs",
        "install --directory src/n && ln -s ../lib.rs src/n/alias.rs",
        "install -vd -m 755 src/n && ln -s ../lib.rs src/n/alias.rs",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn copy_destination_folder_is_not_a_transfer_source() {
    let scratch = transfer_repo();
    let mut ctx = context(&scratch, false);
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen.clear();
    for command in [
        "cp src/a.rs src/ && ln -s lib.rs src/alias.rs",
        "cp -t src/copies src/a.rs && ln -s lib.rs src/copies/alias.rs",
        "cp -rt src/copies src/a && ln -s lib.rs src/copies/alias.rs",
        "mv --target-directory=src/copies src/a && ln -s lib.rs src/copies/alias.rs",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"cp x . && ln -s lib.rs alias.rs", "workdir":"src"})
        ),
        Decision::Allow
    );
}

#[test]
fn sources_stay_order_insensitive_and_refusal_names_a_working_order() {
    let scratch = transfer_repo();
    let ctx = context(&scratch, false);
    for command in [
        "mv src/a src/b && ln -s lib.rs src/a/alias.rs",
        "ln -s lib.rs src/a/alias.rs && cp -r src/a src/b",
    ] {
        let (_, next) = denied(decide(&ctx, "bash", &json!({"command":command})));
        assert!(
            next.contains("Make the link after the move or copy, in a separate command."),
            "{next}"
        );
    }
}
