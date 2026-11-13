# Filtered pack changes

Issue #77. The rule is in [contract §11.1](../contract.md#111-language-pack).

Reuse [`adlc_signals::read_diff_snapshot`](../../crates/adlc-signals/src/diff/snapshot.rs) for changed paths. It disables
configured filter drivers and compares base paths without filters. Keep renamed-away paths too: freeze and snapshots need both
ends of a rename. Use the trusted read command for the other Git reads; do not copy the filter-blanking scan.

The signals reader skips raw-byte mismatches on cached paths with committed transformations. Packs adds a small
raw-byte check for paths in the index or base tree with a `filter` attribute now or at the base. Read base attributes
with `read-tree` into a disposable index and `check-attr --cached`; neither command runs filter programs. Compare each
filtered path's raw bytes with the base blob, including missing files. Read all filtered base blobs with one
`cat-file --batch`. This closes staged edits whose clean filter wrote the base blob back into the index, even after
the attribute is removed from the worktree or index.
The check can move into signals later, without changing pack callers.

For plain files without attributes, the signals snapshot batches the index, attributes and base blobs, then compares
raw bytes using the existing CRLF checkout exception. It reuses those objects for changed-line reads. It takes the full
reader for index flags, links, missing files, changed ignore rules or attributes. This avoids disposable-index setup
before the mutation baseline without trusting the index's stat cache or running configured programs.

For changed lines, read the base blob and working-tree bytes, then compare two plain files in a disposable folder
with `git diff --no-index`. For paths without a current or base filter, normalize CRLF to LF on both sides when
`core.autocrlf`, `text` or `eol` calls for it; `-text` keeps raw bytes. Auto conversion leaves binary data and lone
carriage returns alone. Read only `core.autocrlf` with system and global config allowed, using Git's `bool-or-str`
type to normalize boolean spellings. This config lookup runs no filters, textconv or hooks. All other Git calls stay
isolated; no programs or global config reach the comparison. Keep the existing hunk parser. Delete the
disposable folder on success and error. Untracked files keep their existing all-lines behavior.

The new dependencies reuse the signals reader and trusted Git command rather than maintaining a second filter scan
or program lookup. Scratch-repository [scenarios](../../crates/adlc-packs/tests/filters.rs) cover local and global
drivers, both attribute locations, required drivers, staged and committed-equals-base edits, line numbers and smudge
differences. Git for Windows supplies the shell used to execute the planted filter commands; no separate POSIX shell
installation is required. [Regression scenarios](../../crates/adlc-packs/tests/filter_regressions.rs) cover removed
base filters with staged and unstaged attributes, deterministic racy and stat-clean indexes, and CRLF line numbers.

## Known limits

- A line-ending-only change can return no changed lines after normalization.
- Base attributes use one disposable index per snapshot when the base has `.gitattributes`.
- Smudge-only differences, including expanded large-file pointers, count as changed. This can run more checks, never
  fewer. Filtered paths keep raw bytes. Changed-line comparisons do not apply `ident` or `working-tree-encoding`.
- The signals reader compares base paths on each call. Large trees and large expanded files cost more to inspect.
- Index flags, sparse checkouts and tracked newline paths retain the signals reader's refusals and exceptions.
  Local exclude behavior is unchanged.
- This is not a filesystem sandbox or an atomic snapshot. Concurrent file or attribute changes still need operating-
  system protection.
