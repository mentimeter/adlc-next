//! Links made in a command must not hide its other writes.

use adlc_paths::decide::{Decision, StepContext, decide};
use adlc_paths::shell::read;
use adlc_paths::tools::Target;
use serde_json::json;

#[test]
fn new_links_have_every_possible_place_and_target() {
    let line = read("ln -s a b", None).unwrap();
    let link = &line.commands[0].links[0];
    assert!(link.symbolic);
    assert_eq!(link.places.len(), 2);
    assert_eq!(
        link.places[0].path,
        Target {
            raw: "b".into(),
            cwd: None
        }
    );
    assert_eq!(
        link.places[0].target,
        Target {
            raw: "a".into(),
            cwd: None
        }
    );
    assert_eq!(
        link.places[1].path,
        Target {
            raw: "b/a".into(),
            cwd: None
        }
    );
    assert_eq!(
        link.places[1].target,
        Target {
            raw: "a".into(),
            cwd: Some("b".into())
        }
    );
}

#[test]
fn link_destination_forms_name_the_right_places() {
    for (command, place) in [
        ("ln -sT a b", "b"),
        ("ln -s a b/", "b/a"),
        ("ln -s -t d a", "d/a"),
    ] {
        let line = read(command, None).unwrap();
        let places = &line.commands[0].links[0].places;
        assert_eq!(places.len(), 1, "{command}");
        assert_eq!(places[0].path.raw, place, "{command}");
    }
}

#[test]
fn hard_links_make_no_new_symlink_places() {
    for command in ["ln a b", "cp -l a b", "link a b", "mklink /H b a"] {
        let line = read(command, None).unwrap();
        assert!(
            line.commands
                .iter()
                .flat_map(|cmd| &cmd.links)
                .all(|link| !link.symbolic),
            "{command}"
        );
    }
}

fn context(root: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.into(),
        step: "build".into(),
        may_write: vec!["src/**".into(), "tests/**".into()],
        frozen: vec!["tests/unit/fee_test.rs".into()],
        harness_owned: vec![],
    }
}

fn command(root: &str, command: &str) -> Decision {
    decide(&context(root), "bash", &json!({"command": command}))
}

fn through_link_denied(decision: Decision) {
    match decision {
        Decision::Deny { reason, next } => {
            assert!(reason.contains("which this command makes"), "{reason}");
            assert!(next.contains("Run the commands separately"), "{next}");
        }
        Decision::Allow => panic!("write through a new link must be denied"),
    }
}

#[test]
fn trailing_dot_and_space_link_places_check_both_spellings() {
    for text in [
        "ln -s ../tests/unit src/x. && echo x > src/x/fee_test.rs",
        "ln -s ../tests/unit 'src/x ' && echo x > src/x/fee_test.rs",
        "ln -s ../tests/unit src/x && echo x > src/x./fee_test.rs",
        "ln -s ../tests/unit src/x && echo x > src/x./../a.rs",
    ] {
        through_link_denied(command("/work/repo", text));
    }
    assert_eq!(
        command(
            "/work/repo",
            "ln -s ../tests/unit src/x. && echo x > src/elsewhere/a.rs"
        ),
        Decision::Allow
    );
    let line = read("ln -s ../tests/unit src/x.", None).unwrap();
    assert_eq!(line.commands[0].links[0].places[0].path.raw, "src/x.");
}

#[test]
fn write_through_new_link_is_denied_and_says_run_separately() {
    for separator in ["&&", ";", "\n", "|", "&", "||"] {
        through_link_denied(command(
            "/work/repo",
            &format!("ln -s ../tests/unit src/t {separator} echo x > src/t/fee_test.rs"),
        ));
    }
    let mut broad = context("/work/repo");
    broad.may_write = vec!["**".into()];
    broad.frozen.clear();
    through_link_denied(decide(
        &broad,
        "shell",
        &json!({"command":"ln -s a src/l && echo x > src/l/f"}),
    ));
}

#[test]
fn dot_dot_after_new_link_is_denied() {
    through_link_denied(command(
        "/work/repo",
        "ln -s ../tests/unit src/t && echo x > src/t/../fee_test.rs",
    ));
    through_link_denied(command(
        "/work/repo",
        "ln -s a src/l && cd src/l && echo x > ../f.rs",
    ));
}

#[test]
fn new_link_inside_is_allowed() {
    assert_eq!(
        command("/work/repo", "ln -s lib.rs src/alias.rs"),
        Decision::Allow
    );
}

#[test]
fn a_link_command_does_not_go_through_its_own_link() {
    assert_eq!(command("/work/repo", "ln -sT a src/l"), Decision::Allow);
    assert_eq!(
        command("/work/repo", "ln -s a src/l && echo x > src/later"),
        Decision::Allow
    );
}

#[test]
fn escape_from_workdir_is_denied() {
    let decision = decide(
        &context("/work/repo"),
        "bash",
        &json!({"command":"ln -s ../../outside ../../../x && echo hi > ../../../x/f", "workdir":"src/a/b/c"}),
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
}

#[test]
fn another_links_place_or_target_cannot_go_through_a_new_link() {
    for command_text in [
        "ln -s a src/l && ln -s b src/l/other",
        "ln -s a src/l && ln -s l src/other",
        "ln -s a src/l && ln src/l/f src/other",
        "ln -s a b src && echo x > src/a/f",
        "ln -s a src/l > src/l/log",
    ] {
        through_link_denied(command("/work/repo", command_text));
    }
}

#[cfg(unix)]
#[test]
fn existing_link_into_new_link_is_denied() {
    use adlc_conformance::fixture::Scratch;
    use std::{fs, os::unix::fs::symlink, path::Path};
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "links").unwrap();
    let root = scratch.path.join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests/unit")).unwrap();
    symlink("t", root.join("src/d")).unwrap();
    through_link_denied(command(
        root.to_str().unwrap(),
        "ln -s ../tests/unit src/t && echo x > src/d/fee_test.rs",
    ));
    through_link_denied(command(
        root.to_str().unwrap(),
        "ln -s ../tests/unit src/t && echo x > src/d/../fee_test.rs",
    ));
}
#[test]
fn unrelated_links_and_writes_are_allowed() {
    assert_eq!(
        command("/work/repo", "ln -s a b src && echo x > src/other"),
        Decision::Allow
    );
    assert_eq!(
        command("/work/repo", "ln -s a src/l && ln -s b src/m"),
        Decision::Allow
    );
    assert_eq!(
        command("/work/repo", "cp -l src/a src/b && echo x > src/b"),
        Decision::Allow
    );
}

#[test]
fn writing_before_the_link_is_denied_too() {
    through_link_denied(command("/work/repo", "echo x > src/l/f; ln -s a src/l"));
}

#[test]
fn two_operand_links_check_the_possible_directory_destination() {
    let mut ctx = context("/work/repo");
    ctx.frozen = vec!["src/d/a".into()];
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command":"ln -s a src/d"})), Decision::Deny { reason, .. } if reason.contains("frozen"))
    );
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":"ln -sT a src/d"})),
        Decision::Allow
    );
}

#[cfg(unix)]
#[test]
fn disk_alias_of_a_new_links_parent_is_checked() {
    use adlc_conformance::fixture::Scratch;
    use std::{fs, os::unix::fs::symlink, path::Path};
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "link-parent").unwrap();
    let root = scratch.path.join("repo");
    fs::create_dir_all(root.join("src/real")).unwrap();
    symlink("real", root.join("src/alias")).unwrap();
    let root = root.to_str().unwrap();
    through_link_denied(command(
        root,
        "ln -s a src/alias/l && echo x > src/real/l/f",
    ));
    through_link_denied(command(
        root,
        "ln -s a src/real/l && echo x > src/alias/l/../f",
    ));
    assert_eq!(command(root, "ln -s a src/alias/l"), Decision::Allow);
}
#[test]
fn escape_from_workdir_without_a_following_write_is_denied() {
    let decision = decide(
        &context("/work/repo"),
        "bash",
        &json!({"command":"ln -s ../../outside ../../../x", "workdir":"src/a/b/c"}),
    );
    assert!(
        matches!(decision, Decision::Deny { reason, .. } if reason.contains("outside the repository"))
    );
}
