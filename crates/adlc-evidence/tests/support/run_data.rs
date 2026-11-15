//! Synthetic tree fixtures shared by the stable and verbatim vector runners.
use super::{Repo, git, git_bytes};
use adlc_evidence::{Change, run_data};
use serde_json::Value;

pub fn vectors() -> impl Iterator<Item = Value> {
    include_str!("../../../../conformance/vectors/evidence/patch-id.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
}

pub fn entry(repo: &Repo, path: &[u8], mode: &str, content: &[u8]) {
    let oid = if mode == "160000" {
        git(&repo.0, &["rev-parse", "HEAD"])
    } else {
        String::from_utf8(git_bytes(
            &repo.0,
            &["hash-object", "-w", "--stdin"],
            content,
        ))
        .unwrap()
        .trim()
        .into()
    };
    let mut input = format!("{mode} {oid}\t").into_bytes();
    input.extend_from_slice(path);
    input.push(0);
    git_bytes(&repo.0, &["update-index", "-z", "--index-info"], &input);
}

fn commit(repo: &Repo) -> String {
    git(
        &repo.0,
        &["commit", "-q", "--no-gpg-sign", "-m", "Synthetic run data"],
    );
    git(&repo.0, &["rev-parse", "HEAD"])
}

pub fn fixture(v: &Value) -> (Repo, String, String, Vec<u8>) {
    let repo = Repo::new();
    let mut path = v["path"].as_str().unwrap().as_bytes().to_vec();
    // Git cannot store empty or dot path components. The pure rule below still
    // checks the exact vector path; the object test uses a valid neighboring run.
    if ["", ".."].contains(&v["run"].as_str().unwrap()) {
        path = b".adlc/changes/T-1/data.json".to_vec();
    }
    if v["nonUtf8"] == true {
        path.insert(path.len() - 5, 0xff);
    }
    let old = v["oldMode"].as_str().unwrap();
    let new = v["newMode"].as_str().unwrap();
    if old != "000000" {
        entry(&repo, &path, old, b"old data\n");
    }
    if v["id"] == "patch-id.rename-in" {
        entry(&repo, b"source.md", "100644", b"new data\n");
    }
    // Keep a non-empty setup commit even for an added run file.
    repo.commit("setup.txt", "setup\n");
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    let before = repo.commit("code.rs", "fn answer() {}\n");
    entry(&repo, &path, new, b"new data\n");
    if v["id"] == "patch-id.rename-in" {
        entry(&repo, b"source.md", "000000", b"");
    }
    for other in v["otherPaths"].as_array().unwrap() {
        if v["id"] != "patch-id.rename-in" {
            entry(
                &repo,
                other.as_str().unwrap().as_bytes(),
                "100644",
                b"old data\n",
            );
        }
    }
    commit(&repo);
    (repo, base, before, path)
}

pub fn check(mode: &str) {
    for v in vectors() {
        eprintln!("patch-id vector: {} ({mode})", v["id"]);
        let (repo, base, before, path) = fixture(&v);
        let run = v["run"].as_str().unwrap();
        let rule_path = if v["nonUtf8"] == true {
            path.clone()
        } else {
            v["path"].as_str().unwrap().as_bytes().to_vec()
        };
        let mut paths = vec![rule_path.clone()];
        paths.extend(
            v["otherPaths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap().as_bytes().to_vec()),
        );
        assert_eq!(
            run_data::exempt(
                run,
                &rule_path,
                v["oldMode"].as_str().unwrap().as_bytes(),
                v["newMode"].as_str().unwrap().as_bytes(),
                &paths
            ),
            v["exempt"].as_bool().unwrap(),
            "{} rule",
            v["id"]
        );
        let id = |head: &str| {
            let diff = run_data::change_diff(&repo.0, head, Change { base: &base, run }).unwrap();
            git_bytes(&repo.0, &["patch-id", mode], &diff)
        };
        // patch-id also prints its input commit id, which is all zeroes for a diff.
        let unchanged = id(&before) == id("HEAD");
        let expected = v["exempt"] == true && v["otherPaths"].as_array().unwrap().is_empty();
        assert_eq!(unchanged, expected, "{} {mode}", v["id"]);
        if mode == "--stable" {
            let digest = |head: &str| {
                adlc_evidence::subject(&repo.0, head, Some(Change { base: &base, run }))
                    .unwrap()
                    .patch_id
            };
            assert_eq!(
                digest(&before) == digest("HEAD"),
                expected,
                "{} subject",
                v["id"]
            );
        }
    }
}
