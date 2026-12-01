# Report a gitlink replaced by a symlink as a type change

## Intent

The diff reader reports a submodule link that was replaced by a symlink the way git does, and never reads the repository behind the link ([#160](https://github.com/mentimeter/adlc-next/issues/160)).

- Today the reader follows the symlink and reports the outside repository's current commit as the new value.
- That leaks the commit and the dirty state of a repository outside the clone.
- The signals then judge a change that git does not see.

The reader still treats a real submodule folder as before.

## Done when

1. A committed submodule link replaced by a symlink to an outside repository shows as a type change to that symlink.
   The diff holds no outside commit and matches git status.
2. A submodule link that exists only in the index and is replaced by a symlink shows as an added symlink, the same as git status.
3. The existing submodule link tests pass unchanged.

## Out of scope

- Symlinks that replace a folder above a submodule link. The reader already handles them.

## Changed tests

- `crates/adlc-signals/tests/git_diff.rs`: adds one test for a submodule link replaced by a symlink; the existing tests stay unchanged.

---

## Appendix

### Changes

`crates/adlc-signals/src/diff.rs`: in the gitlink branch of `read_diff_with`, check `symlink_metadata` of the gitlink path before any `.git` probe. When the path is a symlink, report the entry as git does: old mode 160000, new mode 120000, new value the symlink target, `symlink_changed` true. Apply the same check where `complete_raw_diff` probes `disk_path.join(".git")`, and before `gitlink_head` for untracked entries.

### Implementation choices

- Use `std::fs::symlink_metadata` on the joined path; never call `gitlink_head` on a symlink.
- Read the symlink target with `std::fs::read_link`, as the reader already does for ordinary symlinks.

### Test plan

- New test `gitlink_replaced_by_a_symlink_is_a_type_change` in `crates/adlc-signals/tests/git_diff.rs`, Unix only. It builds an outside repository, commits a gitlink at `sub`, replaces `sub` with a symlink to the outside repository, and compares `read_diff` with `git status --porcelain`. It asserts that no file value holds the outside HEAD. A second case keeps the gitlink only in the index.

### Checks

Check 1: `cargo test --offline -p adlc-signals --test git_diff gitlink_replaced_by_a_symlink_is_a_type_change`
Check 2: `cargo test --offline -p adlc-signals --test git_diff gitlink_replaced_by_a_symlink_is_a_type_change`
Check 3: `cargo test --offline -p adlc-signals --test git_diff gitlink`
