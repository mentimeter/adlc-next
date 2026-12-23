use crate::support;
use adlc_evidence::*;
use support::*;

fn subject(repo: &std::path::Path, head: &str, base: Option<&str>) -> Result<Digest, Error> {
    adlc_evidence::subject(repo, head, base.map(|base| Change { base, run: "T-1" }))
}

use adlc_evidence_fixtures::run_data as run_data_vectors;

#[test]
fn run_data_patch_id_vectors() {
    run_data_vectors::check("--stable");
}

#[test]
fn run_data_commit_keeps_the_subject_patch_id() {
    let repo = Repo::new();
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    repo.commit("code.rs", "fn answer() {}\n");
    let before = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    std::fs::create_dir_all(repo.0.join(".adlc/changes/T-1")).unwrap();
    repo.commit(".adlc/changes/T-1/review-verdicts.json", "{}\n");
    let after = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    assert_ne!(before.git_commit, after.git_commit);
    assert_eq!(before.patch_id, after.patch_id);
}

#[test]
fn head_symlink_into_adlc_keeps_run_data_in_both_patch_ids() {
    for target in [
        b"../.adlc".as_slice(),
        b"..\\.ADLC",
        b"../.adlc. ",
        b"../.adlcx",
    ] {
        let repo = Repo::new();
        let base = git(&repo.0, &["rev-parse", "HEAD"]);
        let mut tree = run_data_vectors::Tree::head(&repo);
        tree.entry(&repo, b"src/data", "120000", target);
        let before = tree.commit(&repo);
        tree.entry(
            &repo,
            b".adlc/changes/T-1/spec.md",
            "100644",
            b"new record\n",
        );
        let after = tree.commit(&repo);
        for mode in ["--stable", "--verbatim"] {
            let patch = |head: &str| {
                let diff = run_data::change_diff(
                    &repo.0,
                    head,
                    Change {
                        base: &base,
                        run: "T-1",
                    },
                )
                .unwrap();
                git_bytes(&repo.0, &["patch-id", mode], &diff)
            };
            assert_eq!(
                patch(&before) == patch(&after),
                target == b"../.adlcx",
                "{target:?} {mode}"
            );
        }
    }
}

#[test]
fn head_symlink_inside_adlc_keeps_run_data_in_both_patch_ids() {
    for (path, target, source, expected_change) in [
        (
            ".adlc/c",
            "changes",
            "include_str!(\"../.adlc/c/T-1/spec.md\");\n",
            true,
        ),
        (
            ".ADLC/c",
            "changes/T-1/spec.md",
            "include_str!(\"../.ADLC/c\");\n",
            true,
        ),
        (
            ".AdLc. /c",
            "changes",
            "include_str!(\"../.AdLc. /c/T-1/spec.md\");\n",
            true,
        ),
        (
            ".adlcx/c",
            "changes",
            "include_str!(\"../.adlcx/c/T-1/spec.md\");\n",
            false,
        ),
    ] {
        let repo = Repo::new();
        let base = git(&repo.0, &["rev-parse", "HEAD"]);
        let mut tree = run_data_vectors::Tree::head(&repo);
        tree.entry(&repo, path.as_bytes(), "120000", target.as_bytes());
        tree.entry(&repo, b"src/lib.rs", "100644", source.as_bytes());
        tree.entry(
            &repo,
            b".adlc/changes/T-1/spec.md",
            "100644",
            b"old record\n",
        );
        let before = tree.commit(&repo);
        tree.entry(
            &repo,
            b".adlc/changes/T-1/spec.md",
            "100644",
            b"new record\n",
        );
        let after = tree.commit(&repo);
        for mode in ["--stable", "--verbatim"] {
            let patch = |head: &str| {
                let diff = run_data::change_diff(
                    &repo.0,
                    head,
                    Change {
                        base: &base,
                        run: "T-1",
                    },
                )
                .unwrap();
                git_bytes(&repo.0, &["patch-id", mode], &diff)
            };
            assert_eq!(
                patch(&before) != patch(&after),
                expected_change,
                "{path} -> {target} {mode}"
            );
        }
    }
}

// Plumbing keeps non-ASCII names and gitlinks independent of filesystem support.
#[test]
fn head_gitlinks_keep_run_data_in_both_patch_ids() {
    for path in ["dependency", "vendor/dependency", ".adlc/dependency"] {
        for removed in [false, true] {
            let repo = Repo::new();
            let mut tree = run_data_vectors::Tree::head(&repo);
            tree.entry(&repo, path.as_bytes(), "160000", b"");
            let base = tree.commit(&repo);
            if removed {
                tree.entry(&repo, path.as_bytes(), "000000", b"");
            }
            tree.entry(&repo, b"code.rs", "100644", b"fn answer() {}\n");
            let before = tree.commit(&repo);
            tree.entry(
                &repo,
                b".adlc/changes/T-1/spec.md",
                "100644",
                b"new record\n",
            );
            let after = tree.commit(&repo);
            for mode in ["--stable", "--verbatim"] {
                let patch = |head: &str| {
                    let diff = run_data::change_diff(
                        &repo.0,
                        head,
                        Change {
                            base: &base,
                            run: "T-1",
                        },
                    )
                    .unwrap();
                    git_bytes(&repo.0, &["patch-id", mode], &diff)
                };
                assert_eq!(
                    patch(&before) == patch(&after),
                    removed,
                    "{path} {mode} removed={removed}"
                );
            }
        }
    }
}

fn commit_blob(repo: &std::path::Path, name: &str, data: &[u8]) -> String {
    let blob = String::from_utf8(git_bytes(repo, &["hash-object", "-w", "--stdin"], data)).unwrap();
    git(
        repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "100644",
            blob.trim(),
            name,
        ],
    );
    git(
        repo,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "synthetic tree change",
        ],
    );
    git(repo, &["rev-parse", "HEAD"])
}

#[test]
fn patch_id_ignores_diff_display_configuration_and_file_order() {
    let repo = Repo::new();
    let original: String = (0..40).map(|n| format!("line {n}\n")).collect();
    let blocks = "start\n\nblock {\n    first();\n}\n\nblock {\n    second();\n}\n\nend\n";
    let non_ascii = format!("caf{}.txt", char::from_u32(0xe9).unwrap());
    repo.commit("a.txt", &original);
    repo.commit("z.txt", &original);
    repo.commit("blocks.txt", blocks);
    let base = commit_blob(&repo.0, &non_ascii, original.as_bytes());
    let changed = original
        .replace("line 4\n", "changed four\n")
        .replace("line 16\n", "changed sixteen\n");
    repo.commit("a.txt", &changed);
    repo.commit("z.txt", &changed.replace("four", "FOUR"));
    repo.commit(
        "blocks.txt",
        &blocks.replace(
            "    second();",
            "    inserted();\n}\n\nblock {\n    second();",
        ),
    );
    commit_blob(&repo.0, &non_ascii, changed.as_bytes());
    let before = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    assert!(before.patch_id.is_some());
    git(&repo.0, &["config", "diff.indentHeuristic", "false"]);
    assert_eq!(
        before.patch_id,
        subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id,
        "indent heuristic"
    );
    std::fs::write(repo.0.join(".git/reverse-order"), "z.txt\na.txt\n").unwrap();
    git(&repo.0, &["config", "diff.noprefix", "true"]);
    git(&repo.0, &["config", "diff.interHunkContext", "10"]);
    git(&repo.0, &["config", "diff.orderFile", ".git/reverse-order"]);
    assert_eq!(
        before.patch_id,
        subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id
    );
    git(&repo.0, &["config", "core.quotePath", "false"]);
    assert_eq!(
        before.patch_id,
        subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id,
        "non-ASCII path quoting"
    );
    for path in [".git/info/attributes", ".gitattributes"] {
        std::fs::write(repo.0.join(path), "*.txt -diff\n").unwrap();
        assert_eq!(
            before.patch_id,
            subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id,
            "attributes at {path}"
        );
        std::fs::remove_file(repo.0.join(path)).unwrap();
    }
}

#[test]
fn submodule_patch_id_ignores_local_diff_settings() {
    let repo = Repo::new();
    let old = git(&repo.0, &["rev-parse", "HEAD"]);
    let new = repo.commit("new.txt", "new submodule commit\n");
    git(
        &repo.0,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            &old,
            "sub",
        ],
    );
    git(
        &repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "add gitlink"],
    );
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    git(
        &repo.0,
        &["update-index", "--cacheinfo", "160000", &new, "sub"],
    );
    git(
        &repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "bump gitlink"],
    );
    let before = subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id;
    assert!(before.is_some());
    git(&repo.0, &["config", "diff.submodule", "log"]);
    assert_eq!(
        before,
        subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id,
        "submodule display"
    );
    git(&repo.0, &["config", "diff.ignoreSubmodules", "all"]);
    assert_eq!(
        before,
        subject(&repo.0, "HEAD", Some(&base)).unwrap().patch_id,
        "ignored submodule"
    );
}

#[test]
fn patch_id_uses_merge_base_when_main_moves_without_rebase() {
    let repo = Repo::new();
    git(&repo.0, &["checkout", "-q", "-b", "change"]);
    repo.commit("change.txt", "change\n");
    let before = subject(&repo.0, "change", Some("main")).unwrap();
    assert!(before.patch_id.is_some());
    git(&repo.0, &["checkout", "-q", "main"]);
    repo.commit("independent.txt", "new base\n");
    assert_eq!(
        before.patch_id,
        subject(&repo.0, "change", Some("main")).unwrap().patch_id
    );
}

#[test]
fn patch_id_survives_clean_rebase() {
    let repo = Repo::new();
    git(&repo.0, &["checkout", "-q", "-b", "change"]);
    repo.commit("change.txt", "new behavior\n");
    let before = subject(&repo.0, "HEAD", Some("main")).unwrap();
    assert!(before.patch_id.is_some());
    git(&repo.0, &["checkout", "-q", "main"]);
    repo.commit("unrelated.txt", "independent\n");
    git(&repo.0, &["checkout", "-q", "change"]);
    git(&repo.0, &["rebase", "main"]);
    let after = subject(&repo.0, "HEAD", Some("main")).unwrap();
    assert_ne!(before.git_commit, after.git_commit);
    assert_eq!(before.patch_id, after.patch_id);
}

#[test]
fn different_change_different_patch_id() {
    let repo = Repo::new();
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    repo.commit("change.txt", "first\n");
    let one = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    repo.commit("change.txt", "second\n");
    let two = subject(&repo.0, "HEAD", Some(&base)).unwrap();
    assert!(one.patch_id.is_some());
    assert_ne!(one.patch_id, two.patch_id);
    let empty = subject(&repo.0, &base, Some(&base)).unwrap();
    assert!(empty.patch_id.is_none());
    let no_base = subject(&repo.0, "HEAD", None).unwrap();
    assert!(no_base.patch_id.is_none());
    assert!(
        serde_json::to_value(no_base)
            .unwrap()
            .get("patchId")
            .is_none()
    );
}

/// Each vector is a whitespace-only rewrite or the same text. The stable patch
/// id ignores whitespace, so it matches for all of them. The subject patch id
/// must keep whitespace.
#[test]
fn patch_id_whitespace_vectors() {
    let vectors =
        include_str!("../../../../conformance/vectors/evidence/patch-id-whitespace.jsonl").lines();
    for line in vectors {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let text = |key: &str| v[key].as_str().unwrap().as_bytes();
        let file = text("file");
        let repo = Repo::new();
        let mut tree = run_data_vectors::Tree::head(&repo);
        tree.entry(&repo, file, "100644", text("base"));
        let base = tree.commit(&repo);
        tree.entry(&repo, file, "100644", text("change"));
        let change = tree.commit(&repo);
        git(&repo.0, &["update-ref", "HEAD", &base]);
        let mut tree = run_data_vectors::Tree::head(&repo);
        let moved = if v["moved"] == true {
            tree.entry(&repo, b"moved.txt", "100644", b"moved base\n");
            tree.commit(&repo)
        } else {
            base.clone()
        };
        tree.entry(&repo, file, "100644", text("rewrite"));
        let rewrite = tree.commit(&repo);
        let stable = |head: &str, base: &str| {
            let diff = run_data::change_diff(&repo.0, head, Change { base, run: "T-1" }).unwrap();
            git_bytes(&repo.0, &["patch-id", "--stable"], &diff)
        };
        assert_eq!(
            stable(&change, &base),
            stable(&rewrite, &moved),
            "{} must differ only in whitespace",
            v["id"]
        );
        let one = subject(&repo.0, &change, Some(&base)).unwrap().patch_id;
        let two = subject(&repo.0, &rewrite, Some(&moved)).unwrap().patch_id;
        assert!(one.is_some(), "{}", v["id"]);
        assert_eq!(one == two, v["same"] == true, "{}", v["id"]);
    }
}
