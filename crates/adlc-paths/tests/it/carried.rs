//! Existing links must be checked again at their copy or move destination.
#![cfg(unix)]

use crate::table::{DENY, Want, expect, next, reason, report};
use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{fs, os::unix::fs::symlink};

fn repo() -> (Scratch, StepContext) {
    let scratch = adlc_conformance::target_scratch!("carried");
    for dir in ["repo/src/a/b", "repo/src/a/c", "outside"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    fs::write(scratch.path.join("repo/src/x"), "").unwrap();
    symlink("../../x", scratch.path.join("repo/src/a/b/up")).unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    (scratch, ctx)
}

fn denied(ctx: &StepContext, command: &str) -> (String, String) {
    match decide(ctx, "bash", &json!({"command":command})) {
        Decision::Deny { reason, next } => (reason, next),
        Decision::Allow => panic!("must deny {command}"),
    }
}

const OUTSIDE: Want = reason(&["outside"]);
const SEPARATELY: Want = next(&["copy or move the link"]);

/// One row: group, mayWrite, command, working folder and the expected decision.
type Row = (
    &'static str,
    &'static [&'static str],
    String,
    Option<&'static str>,
    Want,
);

#[test]
fn copies_moves_and_hard_links_check_carried_links_at_their_new_place() {
    let src: &[&str] = &["src/**"];
    let all: &[&str] = &["**"];
    // (group, mayWrite, command, workdir, expected)
    let mut rows: Vec<Row> = Vec::new();
    let mut add =
        |group: &'static str, may_write: &'static [&'static str], commands: &[&str], want: Want| {
            for command in commands {
                rows.push((group, may_write, command.to_string(), None, want));
            }
        };
    add(
        "kept links are checked at their new depth",
        src,
        &[
            "cp -P src/a/b/up src/up",
            "cp -a src/a/b src/b",
            "mv -t src src/a/b/up",
            "git mv src/a/b/up src/up",
        ],
        OUTSIDE,
    );
    add(
        "a same-depth copy is allowed",
        src,
        &["cp -P src/a/b/up src/a/c/up"],
        Want::Allow,
    );
    add(
        "writing through a same-depth copy needs another call",
        src,
        &[
            "cp -P src/a/b/up src/a/c/up && echo hi > src/a/c/up",
            "echo hi > src/a/c/up | cp -P src/a/b/up src/a/c/up",
            "cp -P src/a/b/up src/a/c/up > src/a/c/up",
        ],
        next(&[
            "Run the commands separately: copy or move the link in one command, then write through it in the next, so the core can follow the link.",
        ]),
    );
    add(
        "missing sources carry nothing and plain copies do not keep links",
        src,
        &[
            "cp -P src/missing src/up && echo hi > src/up",
            "mv src/missing src/up && echo hi > src/up",
            "cp src/a/b/up src/up && echo hi > src/up",
            "cp -RL src/a/b/up src/up && echo hi > src/up",
        ],
        Want::Allow,
    );
    add(
        "hard-link copies carry existing symlinks",
        src,
        &[
            "cp -lP src/a/b/up src/up",
            "cp -l src/a/b/up src/up && echo hi > src/up",
            "cp --link -P src/a/b/up src/up",
            "cp --link src/a/b/up src/up && echo hi > src/up",
            "cp -lR src/a/b src/b",
            "mklink /H src/up src/a/b/up",
        ],
        OUTSIDE,
    );
    add(
        "hard-link copies carry existing symlinks in a broad step",
        all,
        &[
            "cp -lP src/a/b/up up && echo hi > up",
            "cp -lR src/a/b bb && echo hi > bb/up",
            "ln src/a/b/up up && echo hi > up",
        ],
        OUTSIDE,
    );
    add(
        "ln hard links carry existing symlinks",
        src,
        &[
            "ln -P src/a/b/up src/up",
            "ln src/a/b/up src/up && echo hi > src/up",
            "ln -L src/a/b/up src/up",
            "ln --physical src/a/b/up src/up",
            "ln --logical src/a/b/up src/up",
            "link src/a/b/up src/up && echo hi > src/up",
            "ln src/a/b/up src/",
            "ln -t src src/a/b/up",
            "ln -T src/a/b/up src/up",
            "ln src/x src/a/b/up src/",
        ],
        OUTSIDE,
    );
    add(
        "hard links still allow regular files and safe carried links",
        src,
        &[
            "cp -l src/x src/copy && echo hi > src/copy",
            "cp --link src/x src/copy",
            "cp -lP src/a/b/up src/a/c/up",
            "cp --link src/a/b/up src/a/c/up",
            "ln -P src/a/b/up src/a/c/up",
            "ln src/a.rs src/b.rs",
            "ln src/a.rs src/b.rs && echo hi > src/b.rs",
            "cp --parents -P src/a/b/up src/z",
            "cp --parents -P ./src/a/b/up src/z",
        ],
        Want::Allow,
    );
    add(
        "writing through a safe carried link needs another call",
        src,
        &[
            "cp -lP src/a/b/up src/a/c/up && echo hi > src/a/c/up",
            "cp --parents -P src/a/b/up src/z && echo hi > src/z/src/a/b/up",
            "cp --parents -P ./src/a/b/up src/z && echo hi > src/z/src/a/b/up",
        ],
        SEPARATELY,
    );
    add(
        "ln through a safe carried link names the link",
        src,
        &["ln src/a/b/up src/a/c/up && echo hi > src/a/c/up"],
        Want::Deny {
            reason: &["goes through the link"],
            next: &["copy or move the link"],
        },
    );
    rows.push((
        "--parents sources with parent segments fail closed",
        all,
        "cp --parents -P ../up ../.. && echo hi > ../../../up".into(),
        Some("src/a/b/k"),
        DENY,
    ));
    rows.push((
        "--parents sources with parent segments fail closed",
        src,
        "cp --parents -P ../up ..".into(),
        Some("src/a/b/k"),
        DENY,
    ));
    rows.push((
        "--parents sources with absolute paths fail closed",
        all,
        "cp --parents -P {root}/src/a/b/up src/z".into(),
        None,
        DENY,
    ));

    let (scratch, base) = repo();
    fs::create_dir_all(scratch.path.join("repo/src/a/b/k")).unwrap();
    fs::create_dir_all(scratch.path.join("repo/src/z")).unwrap();
    fs::write(scratch.path.join("repo/src/a.rs"), "").unwrap();
    let mut failures = Vec::new();
    for (group, may_write, command, workdir, want) in rows {
        let mut ctx = base.clone();
        ctx.may_write = may_write.iter().map(|p| p.to_string()).collect();
        let command = command.replace("{root}", &ctx.root);
        let args = match workdir {
            Some(workdir) => json!({"command": command, "workdir": workdir}),
            None => json!({ "command": command }),
        };
        expect(
            &mut failures,
            format!("{group}: {command}"),
            decide(&ctx, "bash", &args),
            want,
        );
    }
    report(failures);
}

#[test]
fn carried_sources_are_read_through_the_logical_cd_folder() {
    let (scratch, ctx) = repo();
    symlink("a/b", scratch.path.join("repo/src/ab")).unwrap();
    for command in [
        "cd src/ab/.. && cp -P a/b/up up && echo hi > up",
        "cd src/ab/.. && cp -P a/b/up up",
        "cd src/ab/.. && ln a/b/up up && echo hi > up",
    ] {
        let (reason, _) = denied(&ctx, command);
        assert!(reason.contains("outside"), "{command}: {reason}");
    }
}

#[test]
fn absolute_logical_cd_recognises_both_spellings_of_a_linked_root() {
    let (scratch, mut ctx) = repo();
    symlink("a/b", scratch.path.join("repo/src/ab")).unwrap();
    symlink("repo", scratch.path.join("alias")).unwrap();
    let real = scratch.path.join("repo").canonicalize().unwrap();
    let alias = scratch.path.canonicalize().unwrap().join("alias");
    for (root, cd_root) in [(&real, &alias), (&alias, &real)] {
        ctx.root = root.to_str().unwrap().into();
        for suffix in [
            "cp -P a/b/up up && echo hi > up",
            "cp -P a/b/up up",
            "ln a/b/up up && echo hi > up",
        ] {
            let command = format!("cd '{}/src/ab/..' && {suffix}", cd_root.display());
            let (reason, _) = denied(&ctx, &command);
            assert!(reason.contains("outside"), "{command}: {reason}");
        }
    }
}

#[test]
fn carried_trailing_dot_place_blocks_its_folded_spelling() {
    let (scratch, mut ctx) = repo();
    ctx.may_write.push("link".into());
    symlink("src/a", scratch.path.join("repo").join("link")).unwrap();
    let (reason, next) = denied(&ctx, "cp -P link 'src/y.' && echo > src/y/a");
    assert!(reason.contains("goes through the link"), "{reason}");
    assert!(next.contains("copy or move the link"), "{next}");
}

#[test]
fn nested_folder_links_are_found_without_following_linked_folders() {
    let (scratch, ctx) = repo();
    symlink(".", scratch.path.join("repo/src/a/b/loop")).unwrap();
    // Adding one level leaves ../../x inside src, but a later write still
    // needs the newly placed link to exist before it can be followed.
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":"cp -a src/a src/z/"})),
        Decision::Allow
    );
    let (_, next) = denied(&ctx, "cp -a src/a src/z/ && echo hi > src/z/a/b/up");
    assert!(next.contains("copy or move the link"), "{next}");
}

#[test]
fn carried_folder_scan_has_a_shared_entry_limit() {
    let (scratch, ctx) = repo();
    fs::create_dir_all(scratch.path.join("repo/src/large")).unwrap();
    for index in 0..1025 {
        fs::write(scratch.path.join(format!("repo/src/large/f{index}")), "").unwrap();
    }
    let (reason, _) = denied(&ctx, "cp -a src/large src/copy");
    assert!(
        reason.contains("Cannot check the links that `src/large` carries"),
        "{reason}"
    );
    assert!(reason.contains("limit"), "{reason}");
}

#[test]
fn unreadable_link_text_fails_closed() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let (scratch, ctx) = repo();
    symlink(
        OsStr::from_bytes(&[0xff]),
        scratch.path.join("repo/src/bad"),
    )
    .unwrap();
    let (reason, _) = denied(&ctx, "cp -P src/bad src/copied");
    assert!(
        reason.contains("Cannot check the links that `src/bad` carries"),
        "{reason}"
    );
    assert!(reason.contains("UTF-8"), "{reason}");
}

#[test]
fn hard_link_copies_keep_links_even_with_dereference_flags() {
    let (_scratch, mut ctx) = repo();
    for patterns in [vec!["src/**".into()], vec!["**".into()]] {
        ctx.may_write = patterns;
        for command in [
            "cp -lL src/a/b/up src/y && echo hi > src/y",
            "cp -lPL src/a/b/up src/y && echo hi > src/y",
            "cp -lRL src/a/b src/d && echo hi > src/d/up",
        ] {
            let (reason, next) = denied(&ctx, command);
            // In a broad step the folder copy's target is still inside the
            // repo; writing through its new link needs a separate call.
            assert!(
                reason.contains("outside")
                    || (reason.contains("goes through the link")
                        && next.contains("copy or move the link")),
                "{command}: {reason}"
            );
        }
    }
}

#[test]
fn recursive_hard_link_copy_cannot_alias_an_outside_file() {
    let (scratch, mut ctx) = repo();
    fs::write(scratch.path.join("outside/secret"), "").unwrap();
    symlink(
        "../../../../outside/secret",
        scratch.path.join("repo/src/a/b/out"),
    )
    .unwrap();
    ctx.may_write = vec!["**".into()];
    let (reason, _) = denied(&ctx, "cp -lRL src/a/b src/e");
    assert!(reason.contains("outside"), "{reason}");
}

#[test]
fn carried_scans_share_one_budget_across_sources_and_commands() {
    let (scratch, ctx) = repo();
    for dir in ["first", "second"] {
        fs::create_dir_all(scratch.path.join(format!("repo/src/{dir}"))).unwrap();
        for index in 0..600 {
            fs::write(scratch.path.join(format!("repo/src/{dir}/f{index}")), "").unwrap();
        }
        let command = format!("cp -a src/{dir} src/copy");
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow
        );
    }
    for command in [
        "cp -a src/first src/second src/copies/",
        "cp -a src/first src/copy1 && cp -a src/second src/copy2",
    ] {
        let (reason, _) = denied(&ctx, command);
        assert!(reason.contains("limit"), "{reason}");
    }
}
#[test]
fn ln_carried_links_check_frozen_targets_at_the_new_depth() {
    let (scratch, mut ctx) = repo();
    fs::write(scratch.path.join("repo/frozen.txt"), "").unwrap();
    symlink("../frozen.txt", scratch.path.join("repo/src/a/q")).unwrap();
    ctx.may_write = vec!["**".into()];
    ctx.frozen = [
        "",
        ".git",
        ".git/adlc-next",
        ".git/adlc-next/**",
        "frozen.txt",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let (reason, _) = denied(&ctx, "ln src/a/q src/q");
    assert!(reason.contains("frozen"), "{reason}");
    assert!(reason.contains("frozen.txt"), "{reason}");
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":"ln src/a/q src/a/c/q"})),
        Decision::Allow
    );
}
