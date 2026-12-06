//! Reads that the working-tree snapshots of one check share: the recursive listing of a
//! base tree and the bytes of the blobs in it. Both are keyed by a full object id that git
//! printed, so a command that runs between two snapshots cannot change them.
//!
//! A snapshot also reads the clone's config, its index, its attributes and its working
//! files. Those reads are not kept here: each snapshot does them again.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Default)]
struct BaseReads {
    depth: usize,
    /// `ls-tree -r -z <id>` output for each repository and full tree-ish id.
    listings: HashMap<(PathBuf, String), Vec<u8>>,
    /// Object ids that a kept listing printed, for each repository.
    listed: HashSet<(PathBuf, Vec<u8>)>,
    /// Blob bytes for each repository and listed blob id.
    blobs: HashMap<(PathBuf, Vec<u8>), Vec<u8>>,
}

thread_local! {
    static BASE: RefCell<BaseReads> = RefCell::new(BaseReads::default());
}

/// Run `f` as one check whose snapshots share their base reads. The outermost scope drops
/// what it kept when it ends, also on unwind. Outside a scope, every read runs git.
///
/// [`crate::reset_request_reads`] does not drop these reads. Each of them is keyed by a full
/// object id that git printed, and the bytes of an object id cannot change. Git runs
/// without replace objects and without grafts, so no setting can change them either.
pub fn share_base_reads<T>(f: impl FnOnce() -> T) -> T {
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            BASE.with_borrow_mut(|base| {
                base.depth -= 1;
                if base.depth == 0 {
                    *base = BaseReads::default();
                }
            });
        }
    }
    BASE.with_borrow_mut(|base| base.depth += 1);
    let _scope = Scope;
    f()
}

fn active() -> bool {
    BASE.with_borrow(|base| base.depth > 0)
}

/// The object ids in `ls-tree -r -z` output, if every entry has the width of `tree`. That
/// width is the repository's own only when `tree` is a full id: a 40-character abbreviation
/// in a SHA-256 repository lists 64-character ids. An empty listing proves no width.
fn listed_ids(tree: &str, listing: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut ids = Vec::new();
    for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let tab = entry.iter().position(|b| *b == b'\t')?;
        let fields: Vec<_> = entry[..tab].split(|b| *b == b' ').collect();
        let [_, _, id] = fields.as_slice() else {
            return None;
        };
        if id.len() != tree.len() || !crate::object_id(std::str::from_utf8(id).ok()?) {
            return None;
        }
        ids.push(id.to_vec());
    }
    (!ids.is_empty()).then_some(ids)
}

/// The `ls-tree -r -z <tree>` output for `repo`. Inside [`share_base_reads`], a listing of a
/// full id is kept, and later calls for the same repository and id return it without git.
/// `read` runs git. A failure is never kept.
pub fn base_listing<E>(
    repo: &Path,
    tree: &str,
    read: impl FnOnce() -> Result<Vec<u8>, E>,
) -> Result<Vec<u8>, E> {
    if !active() || !crate::object_id(tree) {
        return read();
    }
    let key = (repo.to_path_buf(), tree.to_string());
    if let Some(listing) = BASE.with_borrow(|base| base.listings.get(&key).cloned()) {
        return Ok(listing);
    }
    let listing = read()?;
    if let Some(ids) = listed_ids(tree, &listing) {
        BASE.with_borrow_mut(|base| {
            for id in ids {
                base.listed.insert((repo.to_path_buf(), id));
            }
            base.listings.insert(key, listing.clone());
        });
    }
    Ok(listing)
}

/// The bytes of each blob in `ids`, in order. Inside [`share_base_reads`], the bytes of an id
/// that a kept [`base_listing`] of `repo` printed are kept. `read` runs git for the ids that
/// are not kept yet, each id once, and returns their bytes in the order that it got them.
/// A failure is never kept.
pub fn base_blobs<E>(
    repo: &Path,
    ids: &[&[u8]],
    read: impl FnOnce(&[&[u8]]) -> Result<Vec<Vec<u8>>, E>,
) -> Result<Vec<Vec<u8>>, E> {
    if !active() {
        return read(ids);
    }
    let kept = |id: &[u8]| {
        BASE.with_borrow(|base| base.blobs.get(&(repo.to_path_buf(), id.to_vec())).cloned())
    };
    let mut missing: Vec<&[u8]> = Vec::new();
    for id in ids {
        if kept(id).is_none() && !missing.contains(id) {
            missing.push(id);
        }
    }
    let mut fresh: HashMap<&[u8], Vec<u8>> = HashMap::new();
    if !missing.is_empty() {
        let bytes = read(&missing)?;
        assert_eq!(bytes.len(), missing.len(), "one result for each blob id");
        BASE.with_borrow_mut(|base| {
            for (id, bytes) in missing.iter().zip(&bytes) {
                let key = (repo.to_path_buf(), id.to_vec());
                if base.listed.contains(&key) {
                    base.blobs.insert(key, bytes.clone());
                }
            }
        });
        fresh.extend(missing.into_iter().zip(bytes));
    }
    Ok(ids
        .iter()
        .map(|id| {
            fresh
                .get(id)
                .cloned()
                .or_else(|| kept(id))
                .expect("a kept or fresh blob")
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn listing(entries: &[(&str, &str)]) -> Vec<u8> {
        entries
            .iter()
            .flat_map(|(id, path)| format!("100644 blob {id}\t{path}\0").into_bytes())
            .collect()
    }

    fn list(repo: &Path, tree: &str, bytes: &[u8], runs: &Cell<usize>) -> Vec<u8> {
        base_listing(repo, tree, || {
            runs.set(runs.get() + 1);
            Ok::<_, ()>(bytes.to_vec())
        })
        .unwrap()
    }

    fn blobs(repo: &Path, ids: &[&[u8]], asked: &RefCell<Vec<Vec<Vec<u8>>>>) -> Vec<Vec<u8>> {
        base_blobs(repo, ids, |missing| {
            asked
                .borrow_mut()
                .push(missing.iter().map(|id| id.to_vec()).collect());
            Ok::<_, ()>(
                missing
                    .iter()
                    .map(|id| [b"bytes of ", *id].concat())
                    .collect(),
            )
        })
        .unwrap()
    }

    #[test]
    fn a_scope_keeps_listings_of_full_ids_and_their_blobs_until_it_ends() {
        let repo = Path::new("synthetic");
        let other = Path::new("other");
        let (tree, a, b) = ("1".repeat(40), "a".repeat(40), "b".repeat(40));
        let bytes = listing(&[(&a, "one"), (&b, "two"), (&a, "same")]);
        let runs = Cell::new(0);
        let asked = RefCell::new(Vec::new());
        // Outside a scope, every read runs git.
        list(repo, &tree, &bytes, &runs);
        list(repo, &tree, &bytes, &runs);
        assert_eq!(runs.get(), 2);
        blobs(repo, &[a.as_bytes()], &asked);
        blobs(repo, &[a.as_bytes()], &asked);
        assert_eq!(asked.borrow().len(), 2);
        share_base_reads(|| {
            runs.set(0);
            asked.borrow_mut().clear();
            assert_eq!(list(repo, &tree, &bytes, &runs), bytes);
            assert_eq!(list(repo, &tree, b"other bytes", &runs), bytes);
            assert_eq!(runs.get(), 1, "one listing for one repository and id");
            list(other, &tree, &bytes, &runs);
            assert_eq!(runs.get(), 2, "another repository lists again");
            let ids = [a.as_bytes(), b.as_bytes(), a.as_bytes()];
            let first = blobs(repo, &ids, &asked);
            assert_eq!(first[0], first[2]);
            assert_eq!(first[1], [b"bytes of ", b.as_bytes()].concat());
            assert_eq!(
                *asked.borrow(),
                [vec![a.clone().into_bytes(), b.clone().into_bytes()]]
            );
            // A check boundary inside the scope keeps reads keyed by a full object id.
            crate::reset_request_reads();
            assert_eq!(blobs(repo, &ids, &asked), first);
            list(repo, &tree, &bytes, &runs);
            assert_eq!(asked.borrow().len(), 1);
            assert_eq!(runs.get(), 2);
            // A nested scope shares the outer one and does not end it.
            share_base_reads(|| list(repo, &tree, &bytes, &runs));
            list(repo, &tree, &bytes, &runs);
            assert_eq!(runs.get(), 2);
        });
        share_base_reads(|| {
            runs.set(0);
            list(repo, &tree, &bytes, &runs);
            assert_eq!(runs.get(), 1, "the next scope starts empty");
        });
    }

    #[test]
    fn a_check_boundary_shares_base_reads_until_the_check_returns() {
        let repo = Path::new("synthetic");
        let (tree, a) = ("1".repeat(40), "a".repeat(40));
        let bytes = listing(&[(&a, "one")]);
        let runs = Cell::new(0);
        crate::check_boundary(|| {
            list(repo, &tree, &bytes, &runs);
            list(repo, &tree, &bytes, &runs);
        });
        assert_eq!(runs.get(), 1);
        crate::check_boundary(|| list(repo, &tree, &bytes, &runs));
        assert_eq!(runs.get(), 2, "each check reads the base again");
    }

    #[test]
    fn only_ids_that_a_kept_listing_printed_in_full_are_kept() {
        let repo = Path::new("synthetic");
        let (a, long) = ("a".repeat(40), "c".repeat(64));
        let runs = Cell::new(0);
        let asked = RefCell::new(Vec::new());
        share_base_reads(|| {
            // A ref name, an abbreviation and a malformed id are listed every time.
            for tree in ["HEAD".to_string(), "1".repeat(39), "G".repeat(40)] {
                let bytes = listing(&[(&a, "one")]);
                list(repo, &tree, &bytes, &runs);
                list(repo, &tree, &bytes, &runs);
            }
            assert_eq!(runs.get(), 6);
            // Forty characters can abbreviate a SHA-256 id: git then lists 64-character ids.
            let short = "2".repeat(40);
            list(repo, &short, &listing(&[(&long, "one")]), &runs);
            list(repo, &short, &listing(&[(&long, "one")]), &runs);
            assert_eq!(runs.get(), 8);
            // An empty or unreadable listing proves no width.
            let empty = "3".repeat(40);
            list(repo, &empty, b"", &runs);
            list(repo, &empty, b"", &runs);
            list(repo, &empty, b"100644 blob\0", &runs);
            assert_eq!(runs.get(), 11);
            // No listing printed these ids, so their bytes are read every time.
            blobs(repo, &[a.as_bytes(), long.as_bytes()], &asked);
            blobs(repo, &[a.as_bytes(), long.as_bytes()], &asked);
            assert_eq!(asked.borrow().len(), 2);
            // A SHA-256 listing of a full id keeps its ids.
            let tree = "4".repeat(64);
            list(repo, &tree, &listing(&[(&long, "one")]), &runs);
            blobs(repo, &[long.as_bytes()], &asked);
            blobs(repo, &[long.as_bytes()], &asked);
            assert_eq!(asked.borrow().len(), 3);
            // The listing of one repository keeps no blob of another.
            blobs(Path::new("other"), &[long.as_bytes()], &asked);
            assert_eq!(asked.borrow().len(), 4);
        });
    }

    #[test]
    fn failures_are_not_kept_and_an_unwind_ends_the_scope() {
        let repo = Path::new("synthetic");
        let (tree, a) = ("1".repeat(40), "a".repeat(40));
        let bytes = listing(&[(&a, "one")]);
        let runs = Cell::new(0);
        let asked = RefCell::new(Vec::new());
        share_base_reads(|| {
            assert!(base_listing(repo, &tree, || Err::<Vec<u8>, _>(())).is_err());
            list(repo, &tree, &bytes, &runs);
            assert_eq!(runs.get(), 1, "a failed listing is read again");
            assert!(base_blobs(repo, &[a.as_bytes()], |_| Err::<Vec<Vec<u8>>, _>(())).is_err());
            blobs(repo, &[a.as_bytes()], &asked);
            assert_eq!(asked.borrow().len(), 1, "a failed blob read is read again");
        });
        let result = std::panic::catch_unwind(|| {
            share_base_reads(|| {
                list(repo, &tree, &bytes, &Cell::new(0));
                // Each thread has its own scope.
                std::thread::scope(|scope| {
                    scope.spawn(|| assert!(!active()));
                });
                panic!("synthetic unwind");
            })
        });
        assert!(result.is_err());
        assert!(!active());
        share_base_reads(|| {
            runs.set(0);
            list(repo, &tree, &bytes, &runs);
            assert_eq!(runs.get(), 1, "an unwind drops the kept reads");
        });
    }
}
