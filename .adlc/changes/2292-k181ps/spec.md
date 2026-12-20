# Replace the file list in the plan approval prompt with a scope line

## Intent

The first plan approval prompt lists every planned file, one bullet each, so a large plan pushes the spec link far down. One fixed-shape line tells the owner how big the change is and where it lands. See [issue #2292](https://github.com/mentimeter/adlc-next/issues/2292).

## Done when

1. The first plan approval prompt has no `What changes:` list. It shows one scope line in the same place, such as ``Can change any file under `src`.``
2. One table maps each case of the issue's "The line" table to its expected line. It also has rows for kind order, area rules, an empty scope, and a 200-entry scope that gives one line.
3. The line that names files raising signals reads as before.
4. The "Added by the planning agent" list reads as before.

## Behavior choices

- A non-critical glob whose folder is the same as the one main glob's folder reads as `its <kinds>`, as in the issue's table. Any other non-critical glob reads `any <kind> under <folder>`.
- A glob with no folder before its first glob character uses `the repository root` as its folder.

## Out of scope

- The repeat approval question. Its list already has a cap.
- The plan's change list that human-gate checks read. This change does not edit it.
- Links from the prompt to each file. The line names at most one file, so it has no links.

## Changed tests

- `crates/adlc-core/src/approval_request.rs`: the table test of the old list becomes the table test of the scope line.
- `crates/adlc-core/tests/it/plan_review.rs`: the expected prompt shows the scope line.

---

## Appendix

### Links

- `https://example.test/…/ViewModeSwitcher.tsx`: out of scope. A synthetic example link in the issue; it names no real page.

### Changes

- [`crates/adlc-core/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/approval_request.rs#L155-L204): `support_file` becomes a function that returns `Option<Kind>` (test, story, snapshot, mock, fixture), first match wins. `what_changes` becomes `scope_line(scope, kind_of) -> Option<String>`, which builds the line from main files, areas and kind counts by the issue's rules. Check 2.
- [`crates/adlc-core/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/approval_request.rs#L99-L126): `first_question` builds `kind_of` from `signals::test_path_matcher` checked first, then the name rules. It pushes the scope line where the list was. The run base read and the `view_url` closure go away. Check 1, Check 3, Check 4.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/docs/contract.md?plain=1#L14974-L14980): §7.1, packet field `approvalPrompt`, part 5 describes the scope line and its rules in place of the `What changes:` list. No check: docs are not tested.

### Implementation choices

- Area is the first two folders of the path, one folder when there is only one, or `the repository root` at the top level. Areas sort by count, largest first, then by name. At most three areas, then `and <n> more areas`.
- Kind counts use singular for 1 and plural otherwise. Kinds with no entries are left out. Lists join with `, ` and a final ` and `.
- `.` returns `Can change any file in the repository.` and ignores every other entry.
- Glob characters are `*`, `?` and `[`. Glob roots list like areas, at most three. Concrete main files with a glob add `and <n> other files`.

### Test plan

- Test: [`crates/adlc-core/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/approval_request.rs#L714-L761): `scope_line_reads_each_case` replaces `what_changes_lists_and_links_the_change_itself`. One row per case in the issue's table, plus rows for a snapshot under a test folder (counts as a test), files under `fixtures` (count as fixtures), a top-level entry, a one-folder entry, a tie in area counts sorted by name, an empty scope (`None`), and 200 entries that give one line with no newline.
- Test: [`crates/adlc-core/tests/it/plan_review.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/tests/it/plan_review.rs#L1039-L1085): `off_keeps_the_approval_packet` expects ``Can change any file under `src`.`` in place of the list, with the spec link after it.
- Unchanged: these tests already cover behavior that must stay the same.
  - [`crates/adlc-core/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/approval_request.rs#L763-L800): `the_planned_signals_line_groups_paths_by_signal`.
  - [`crates/adlc-core/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/approval_request.rs#L660-L712): `the_plan_summary_never_cuts_the_spec`.

### Checks

Check 1: `cargo test --offline -p adlc-core off_keeps_the_approval_packet`
Check 2: `cargo test --offline -p adlc-core scope_line_reads_each_case`
Check 3: `cargo test --offline -p adlc-core the_planned_signals_line_groups_paths_by_signal`
Check 4: `cargo test --offline -p adlc-core the_plan_summary_never_cuts_the_spec`
