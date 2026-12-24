//! The guard and the switched copy of mutation (contract section 8, "Writes outside the
//! worktree"). The copy lives in a folder outside the worktree whose `owner.json` names its
//! checkout. Only the copy of the guarded checkout is closed to agent writes.
//!
//! The guard runs these cases on Unix only, so the whole module is Unix only.
#![cfg(unix)]

use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};
use std::path::Path;

fn folder(base: &Path, name: &str, owner: Option<&Path>) -> std::path::PathBuf {
    let dir = base.join(name);
    std::fs::create_dir_all(dir.join("build/debug")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    if let Some(owner) = owner {
        std::fs::write(
            dir.join(adlc_paths::switched_copy::OWNER_FILE),
            json!({"top": owner, "state": "/runs/r1/mutation"}).to_string(),
        )
        .unwrap();
    }
    dir
}

/// `path` as a home path: `~/`, a `..` for each part of the home folder, then the path.
fn from_home(path: &Path) -> String {
    let home = adlc_paths::decide::home_folder().expect("a home folder");
    let up = home.components().skip(1).map(|_| "..").collect::<Vec<_>>();
    format!(
        "~/{}/{}",
        up.join("/"),
        path.to_str().unwrap().trim_start_matches('/')
    )
}

/// Each row: the case, the request, and whether the guard allows it.
#[test]
fn only_the_switched_copy_of_the_guarded_checkout_is_closed_to_writes() {
    let scratch = adlc_conformance::fixture::Scratch::temp("switched-copy-guard");
    let base = std::fs::canonicalize(&scratch.path).unwrap();
    let root = base.join("repo");
    let other = base.join("other-repo");
    for repo in [&root, &other] {
        std::fs::create_dir_all(repo.join("src")).unwrap();
    }
    let ours = folder(&base, "adlc-next-switched-0123456789abcdef", Some(&root));
    let theirs = folder(&base, "adlc-next-switched-fedcba9876543210", Some(&other));
    let unowned = folder(&base, "adlc-next-switched-00000000aaaaaaaa", None);
    let ours_kept = folder(&base, "adlc-next-kept-0123456789abcdef", Some(&root));
    std::fs::create_dir_all(ours_kept.join("switched/src")).unwrap();
    std::fs::create_dir_all(ours_kept.join("switched/build/debug")).unwrap();
    let theirs_kept = folder(&base, "adlc-next-kept-fedcba9876543210", Some(&other));
    std::fs::create_dir_all(theirs_kept.join("switched/src")).unwrap();
    let unowned_kept = folder(&base, "adlc-next-kept-00000000aaaaaaaa", None);
    std::fs::create_dir_all(unowned_kept.join("switched/src")).unwrap();
    let plain = folder(&base, "notes", None);
    let write = |path: &Path| json!({"tool":"write","args":{"filePath":path,"content":"x\n"}});
    let bash = |command: String| json!({"tool":"bash","args":{"command":command}});
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "a test binary in this checkout's copy",
            write(&ours.join("build/debug/it")),
            false,
        ),
        (
            "a source file of this checkout's copy",
            write(&ours.join("src/lib.rs")),
            false,
        ),
        (
            "the owner file of this checkout's copy",
            write(&ours.join("owner.json")),
            false,
        ),
        (
            "a shell removal of this checkout's build",
            bash(format!("rm -rf {}", ours.join("build").display())),
            false,
        ),
        (
            "a shell redirect into this checkout's copy",
            bash(format!("echo x > {}", ours.join("src/lib.rs").display())),
            false,
        ),
        (
            "a path through a folder that does not exist",
            write(&base.join("nope/../adlc-next-switched-0123456789abcdef/build/debug/it")),
            false,
        ),
        (
            "a shell copy through a folder that does not exist",
            bash(format!(
                "cp /dev/null {}",
                base.join("nope/../adlc-next-switched-0123456789abcdef/src/lib.rs")
                    .display()
            )),
            false,
        ),
        (
            "a home path that climbs to the copy",
            write(Path::new(&from_home(&ours.join("build/debug/it")))),
            false,
        ),
        (
            "a source file of this checkout's kept copy",
            write(&ours_kept.join("switched/src/lib.rs")),
            false,
        ),
        (
            "a build file of this checkout's kept copy",
            write(&ours_kept.join("switched/build/debug/it")),
            false,
        ),
        (
            "a shell removal of this checkout's kept build",
            bash(format!(
                "rm -rf {}",
                ours_kept.join("switched/build").display()
            )),
            false,
        ),
        (
            "the copy of another checkout",
            write(&theirs.join("src/lib.rs")),
            true,
        ),
        (
            "a folder with the name and no owner",
            write(&unowned.join("src/lib.rs")),
            true,
        ),
        (
            "the kept copy of another checkout",
            write(&theirs_kept.join("switched/src/lib.rs")),
            true,
        ),
        (
            "a kept folder with the name and no owner",
            write(&unowned_kept.join("switched/src/lib.rs")),
            true,
        ),
        (
            "another folder outside the worktree",
            write(&plain.join("notes.md")),
            true,
        ),
    ];
    for (index, (name, request, allowed)) in rows.into_iter().enumerate() {
        let input = json!({
            "id": format!("switched-copy-{index}"),
            "context": {"harness":"opencode","step":"build","root":root,"mayWrite":["src/**"],"protected":[],"harnessOwned":[]},
            "request": request,
        });
        let reply = tool_before_reply(&input);
        assert_eq!(
            reply["decision"],
            if allowed { "allow" } else { "deny" },
            "{name}: {reply}"
        );
        if !allowed {
            assert!(
                reply["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("switched copy")),
                "{name}: the denial names the rule: {reply}"
            );
        }
    }
}
