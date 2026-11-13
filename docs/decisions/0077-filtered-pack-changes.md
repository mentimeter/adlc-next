# Filtered pack changes

Issue #77. The rule is in [contract §11.1](../contract.md#111-language-pack).

Reuse [`adlc_signals::read_diff`](../../crates/adlc-signals/src/diff.rs) for changed paths. It disables configured
filter drivers and hashes base paths without filters. Keep renamed-away paths too: freeze and snapshots need both
ends of a rename. Use the trusted read command for the other Git reads; do not copy the filter-blanking scan.

The signals reader skips raw-byte mismatches on cached paths with committed transformations. Packs adds a small
raw-byte check for paths in the index or base tree that currently have a `filter` attribute. Compare their unfiltered
hash with the base blob, including missing files. This closes staged edits whose clean filter wrote the base blob
back into the index. The check can move into signals later, without changing pack callers.

For changed lines, read the base blob and working-tree bytes, then compare two plain files in a disposable folder
with `git diff --no-index`. No clone attributes or global config reach that comparison. Keep the existing hunk parser.
Delete the disposable folder on success and error. Untracked files keep their existing all-lines behavior.

The new dependencies reuse the signals reader and trusted Git command rather than maintaining a second filter scan
or program lookup. Scratch-repository [scenarios](../../crates/adlc-packs/tests/filters.rs) cover local and global
drivers, both attribute locations, required drivers, staged and committed-equals-base edits, line numbers and smudge
differences. Git for Windows supplies the shell used to execute the planted filter commands; no separate POSIX shell
installation is required.

## Known limits

- Smudge-only differences, including expanded large-file pointers, count as changed. This can run more checks, never
  fewer. The filtered-path raw-byte check and changed-line comparison do not apply built-in conversions such as
  `eol`, `ident` or `working-tree-encoding`. The reused reader retains its existing line-ending behavior elsewhere.
- The signals reader hashes base paths on each call. Packs also reads the base tree and checks current attributes;
  each additional filtered path is hashed separately. Large trees and large expanded files cost more to inspect.
- Removing the filter attribute from both the working tree and index after staging can still hide a cached edit when
  the base's transformation causes signals to skip it. The pack supplement checks current attributes, not historical
  attribute rules. Index flags, sparse checkouts and tracked newline paths retain the signals reader's refusals and
  exceptions. Local exclude behavior is unchanged.
- This is not a filesystem sandbox or an atomic snapshot. Concurrent file or attribute changes still need operating-
  system protection.
