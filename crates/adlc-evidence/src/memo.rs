use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type Key = (PathBuf, Vec<String>);

#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) struct SubjectKey {
    repo: PathBuf,
    head: String,
    base: Option<String>,
}

#[derive(Default)]
struct Memo {
    depth: usize,
    reads: HashMap<Key, Vec<u8>>,
    subjects: HashMap<SubjectKey, crate::Digest>,
}

thread_local! {
    static MEMO: RefCell<Memo> = RefCell::new(Memo::default());
}

struct Scope;

impl Drop for Scope {
    fn drop(&mut self) {
        MEMO.with_borrow_mut(|memo| {
            memo.depth -= 1;
            if memo.depth == 0 {
                memo.reads.clear();
                memo.subjects.clear();
            }
        });
    }
}

pub fn reuse_object_reads<T>(f: impl FnOnce() -> T) -> T {
    MEMO.with_borrow_mut(|memo| memo.depth += 1);
    let _scope = Scope;
    f()
}

pub(crate) fn key(repo: &Path, args: &[&str], input: &[u8]) -> Option<Key> {
    if !input.is_empty() || !MEMO.with_borrow(|memo| memo.depth > 0) {
        return None;
    }
    let oid = match args {
        ["cat-file", "commit", oid]
        | ["ls-tree", "-z", oid]
        | ["show", "-s", "--format=%B", oid] => *oid,
        ["show", path] => path.strip_suffix(":statement.json")?,
        _ => return None,
    };
    if !full_oid(oid) {
        return None;
    }
    Some((
        repo.to_path_buf(),
        args.iter().map(|s| s.to_string()).collect(),
    ))
}

fn full_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn subject_key(repo: &Path, head: &str, base: Option<&str>) -> Option<SubjectKey> {
    if !MEMO.with_borrow(|memo| memo.depth > 0)
        || !full_oid(head)
        || base.is_some_and(|base| !full_oid(base))
    {
        return None;
    }
    Some(SubjectKey {
        repo: repo.to_path_buf(),
        head: head.into(),
        base: base.map(str::to_string),
    })
}

pub(crate) fn subject(key: &SubjectKey) -> Option<crate::Digest> {
    MEMO.with_borrow(|memo| memo.subjects.get(key).cloned())
}

pub(crate) fn insert_subject(key: SubjectKey, digest: crate::Digest) {
    MEMO.with_borrow_mut(|memo| memo.subjects.insert(key, digest));
}

pub(crate) fn get(key: &Key) -> Option<Vec<u8>> {
    MEMO.with_borrow(|memo| memo.reads.get(key).cloned())
}

pub(crate) fn insert(key: Key, bytes: Vec<u8>) {
    MEMO.with_borrow_mut(|memo| memo.reads.insert(key, bytes));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_full_id_reads_with_empty_input_qualify() {
        let repo = Path::new("synthetic");
        let oid = "a".repeat(40);
        assert!(key(repo, &["cat-file", "commit", &oid], &[]).is_none());
        reuse_object_reads(|| {
            for width in [40, 64] {
                let oid = "a".repeat(width);
                let path = format!("{oid}:statement.json");
                for args in [
                    vec!["cat-file", "commit", &oid],
                    vec!["ls-tree", "-z", &oid],
                    vec!["show", "-s", "--format=%B", &oid],
                    vec!["show", &path],
                ] {
                    assert!(key(repo, &args, &[]).is_some());
                    assert!(key(repo, &args, b"input").is_none());
                    let mut extra = args;
                    extra.push("--");
                    assert!(key(repo, &extra, &[]).is_none());
                }
            }
            for oid in [
                "HEAD".into(),
                "a".repeat(39),
                "a".repeat(41),
                "A".repeat(40),
                "g".repeat(40),
            ] {
                assert!(key(repo, &["cat-file", "commit", &oid], &[]).is_none());
            }
            assert!(key(repo, &["show", &format!("{oid}:other.json")], &[]).is_none());
            assert!(key(repo, &["cat-file", "blob", &oid], &[]).is_none());
            assert!(key(repo, &["rev-parse", &oid], &[]).is_none());
            let first = key(repo, &["cat-file", "commit", &oid], &[]).unwrap();
            insert(first.clone(), b"synthetic bytes".to_vec());
            assert_eq!(get(&first).unwrap(), b"synthetic bytes");
            let other = key(Path::new("other"), &["cat-file", "commit", &oid], &[]).unwrap();
            assert!(get(&other).is_none());
        });
    }
}
