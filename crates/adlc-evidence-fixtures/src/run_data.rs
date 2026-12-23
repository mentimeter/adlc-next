//! Synthetic tree fixtures shared by the stable and verbatim vector runners.
//! The subject patch id is the verbatim one.
use adlc_conformance::repo::{Repo, git, git_bytes};
use adlc_evidence::{Change, reuse_object_reads, run_data};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

pub fn vectors() -> impl Iterator<Item = Value> {
    include_str!("../../../conformance/vectors/evidence/patch-id.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
}

// Keep raw paths out of both the worktree and the index: Windows cannot
// represent every vector name, and update-index applies platform path checks.
pub struct Tree(BTreeMap<Vec<u8>, (String, String)>, Written);

/// The id of each object that this tree already wrote, by repository, object type and
/// exact input: the blob content, or the `mktree -z` input. Git writes the same object for
/// the same input, so the same content or a folder that a commit did not change needs no
/// second git start.
type Written = RefCell<HashMap<(PathBuf, &'static str, Vec<u8>), String>>;

/// The id of the object that `args` writes from `input`, written once for each input.
fn write_once(
    repo: &Repo,
    written: &Written,
    kind: &'static str,
    args: &[&str],
    input: &[u8],
) -> String {
    let key = (repo.0.clone(), kind, input.to_vec());
    if let Some(oid) = written.borrow().get(&key) {
        return oid.clone();
    }
    let oid: String = String::from_utf8(git_bytes(&repo.0, args, input))
        .unwrap()
        .trim()
        .into();
    written.borrow_mut().insert(key, oid.clone());
    oid
}

impl Tree {
    pub fn head(repo: &Repo) -> Self {
        let raw = git_bytes(&repo.0, &["ls-tree", "-r", "-z", "HEAD"], &[]);
        let entries = raw
            .split(|b| *b == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let tab = entry.iter().position(|b| *b == b'\t').unwrap();
                let header = std::str::from_utf8(&entry[..tab]).unwrap();
                let fields: Vec<_> = header.split(' ').collect();
                (
                    entry[tab + 1..].to_vec(),
                    (fields[0].into(), fields[2].into()),
                )
            })
            .collect();
        Self(entries, Written::default())
    }

    pub fn entry(&mut self, repo: &Repo, path: &[u8], mode: &str, content: &[u8]) {
        if mode == "000000" {
            self.0.remove(path);
            return;
        }
        let oid = if mode == "160000" {
            git(&repo.0, &["rev-parse", "HEAD"])
        } else {
            write_once(
                repo,
                &self.1,
                "blob",
                &["hash-object", "-w", "--stdin"],
                content,
            )
        };
        self.0.insert(path.to_vec(), (mode.into(), oid));
    }

    pub fn commit(&self, repo: &Repo) -> String {
        let entries: Vec<_> = self
            .0
            .iter()
            .map(|(path, (mode, oid))| (path.as_slice(), mode.as_str(), oid.as_str()))
            .collect();
        let tree = write_tree(repo, &entries, &self.1);
        // Repo config supplies the same identity and disabled signing as Repo::commit.
        let oid = git(
            &repo.0,
            &[
                "commit-tree",
                &tree,
                "-p",
                "HEAD",
                "-m",
                "Synthetic run data",
            ],
        );
        git(&repo.0, &["update-ref", "HEAD", &oid]);
        oid
    }
}

fn write_tree(repo: &Repo, entries: &[(&[u8], &str, &str)], written: &Written) -> String {
    let mut input = Vec::new();
    let mut directories = BTreeMap::<_, Vec<_>>::new();
    for &(path, mode, oid) in entries {
        if let Some(slash) = path.iter().position(|b| *b == b'/') {
            directories
                .entry(&path[..slash])
                .or_default()
                .push((&path[slash + 1..], mode, oid));
        } else {
            let kind = if mode == "160000" { "commit" } else { "blob" };
            input.extend_from_slice(format!("{mode} {kind} {oid}\t").as_bytes());
            input.extend_from_slice(path);
            input.push(0);
        }
    }
    for (name, children) in directories {
        let oid = write_tree(repo, &children, written);
        input.extend_from_slice(format!("040000 tree {oid}\t").as_bytes());
        input.extend_from_slice(name);
        input.push(0);
    }
    write_once(repo, written, "tree", &["mktree", "-z"], &input)
}

/// Builds the vector's commits in a copy of `start`, a repository with one commit.
pub fn fixture(start: &Repo, v: &Value) -> (Repo, String, String, Vec<u8>) {
    let repo = start.copy();
    let mut tree = Tree::head(&repo);
    let mut path = v["path"].as_str().unwrap().as_bytes().to_vec();
    // Git cannot store empty or dot path components. The pure rule below still
    // checks the exact vector path; the object test uses a valid neighboring run.
    if ["", ".."].contains(&v["run"].as_str().unwrap()) {
        path = b".adlc/changes/T-1/ticket.json".to_vec();
    }
    if v["nonUtf8"] == true {
        path.insert(path.len() - 5, 0xff);
    }
    let old = v["oldMode"].as_str().unwrap();
    let new = v["newMode"].as_str().unwrap();
    if old != "000000" {
        tree.entry(&repo, &path, old, b"old data\n");
    }
    if v["id"] == "patch-id.rename-in" {
        tree.entry(&repo, b"source.md", "100644", b"new data\n");
    }
    // Keep a non-empty setup commit even for an added run file.
    tree.entry(&repo, b"setup.txt", "100644", b"setup\n");
    let base = tree.commit(&repo);
    tree.entry(&repo, b"code.rs", "100644", b"fn answer() {}\n");
    if let Some(path) = v["headGitlink"].as_str() {
        tree.entry(&repo, path.as_bytes(), "160000", b"");
    }
    let before = tree.commit(&repo);
    tree.entry(&repo, &path, new, b"new data\n");
    if v["id"] == "patch-id.rename-in" {
        tree.entry(&repo, b"source.md", "000000", b"");
    }
    for other in v["otherPaths"].as_array().unwrap() {
        if v["id"] != "patch-id.rename-in" {
            tree.entry(
                &repo,
                other.as_str().unwrap().as_bytes(),
                "100644",
                b"old data\n",
            );
        }
    }
    tree.commit(&repo);
    (repo, base, before, path)
}

/// Checks every vector. Each vector has its own repository, so a few threads share the
/// vectors: the time is almost all git starts, which cost the most on Windows.
pub fn check(mode: &str) {
    let vectors: Vec<Value> = vectors().collect();
    // Each vector gets its own copy of one start repository, without a git start.
    let start = Repo::new();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(v) =
                    vectors.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    // One read scope for each vector, as one request or one verify has.
                    // The subject then reuses the change diff that `id` built for the
                    // same commits, base and run. A different run or base is another key,
                    // so a subject that excluded other paths would still differ.
                    reuse_object_reads(|| check_one(&start, v, mode));
                }
            });
        }
        // The first vector also runs outside a read scope, so the subject builds its own
        // diff there with nothing kept.
        scope.spawn(|| check_one(&start, &vectors[0], mode));
    });
}

fn check_one(start: &Repo, v: &Value, mode: &str) {
    eprintln!("patch-id vector: {} ({mode})", v["id"]);
    let (repo, base, before, path) = fixture(start, v);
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
    let expected = v["exempt"] == true
        && v["otherPaths"].as_array().unwrap().is_empty()
        && v["headGitlink"].is_null();
    assert_eq!(unchanged, expected, "{} {mode}", v["id"]);
    // The subject patch id uses the same exclusions, whichever raw mode runs.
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
