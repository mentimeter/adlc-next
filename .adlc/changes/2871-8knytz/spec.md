# Find a run by its id from any directory

## Intent

A run id is unique on the machine, but the owner must enter the run's repository to use it. The commands that select a run by id should find it from any folder. See [issue #2871](https://github.com/mentimeter/adlc-next/issues/2871).

## Done when

1. From another repository, `adlc-next stop --run ID` finds the run and asks the same confirmation as in the run's repository.
2. From a folder outside any git repository, `stop --run ID` also finds the run and asks the same confirmation.
3. In the run's own repository and in its worktrees, `stop --run ID` works as today.
4. From another repository, `status`, `why`, `report` and `artifacts` with `--run ID` give the same reply as in the run's repository.
5. From another repository, `resume` and `reopen` with `--run ID` reach the run and ask the same confirmation as in its repository.
6. An id that no repository holds gets `unknown-run`, which names the places searched. Outside a git repository the refusal is the same, not `no-repo`.
7. A run in a temporary folder that the personal repository list leaves out is found from its own repository, not from another one.
8. A lookup from another repository leaves that run's folder unchanged.
9. Outside the run's repository, `--run` takes only a run id. A handle, folder name or path finds nothing there. (added by the planning agent)
10. The `--remote` forms work as today.

## Out of scope

- A local `archive` command. The owner chose "Leave archive as is": `archive` keeps working only with `--remote`.
- Commands outside the owner's choice "All listed commands", such as `next`, `done`, `approve`, `move`, `repin` and `feedback`.
- A new personal run index. The lookup reads the existing personal repository list.
- Chat actions, such as the stop confirmation from a chat.
- A run whose repository is not in the list: it is found only from its own repository. This covers runs in temporary folders and runs whose list entry was skipped.
- No existing check, vector or assertion is weakened, and new cases are table rows or unit tests: a rule for how the work is done, not an outcome that a check shows.

## Changed tests

- `crates/adlc-next/tests/cli/cli.rs`: new rows for the lookup from another folder, next to the stop and status rows.
- `crates/adlc-next/tests/lifecycle/stop.rs`: may gain a row next to the worktree case.

---

## Appendix

### Links

- [`crates/adlc-next/src/cli.rs` L131-L170](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-next/src/cli.rs#L131-L170): resolves `--run` only through `git::discover(cwd)`. Changes.
- [`crates/adlc-next/src/cli.rs` L180-L300](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-next/src/cli.rs#L180-L300): `report`, `artifacts` and `reopen` pass `cwd` to the core. Changes.
- [`crates/adlc-next/src/cli.rs` L941-L1023](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-next/src/cli.rs#L941-L1023): `stop` reads `current_dir` again; `resume` discovers from `cwd`. Changes.
- [`crates/adlc-next/src/cli.rs` L1526-L1553](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-next/src/cli.rs#L1526-L1553): `status` and `why` reach the engine through `engine()`, which reads `current_dir`. Changes.
- [`crates/adlc-core/src/state.rs` L1238-L1268](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-core/src/state.rs#L1238-L1268): `select_run`. Unchanged; the fast path in the current repository.
- [`crates/adlc-core/src/state.rs` L1718-L1724](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-core/src/state.rs#L1718-L1724): the shared `unknown_run` refusal. Unchanged.
- [`crates/adlc-core/src/dashboard/repos.rs` L17-L104](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/crates/adlc-core/src/dashboard/repos.rs#L17-L104): the list path, `read`, `temporary` and `kept`. Read only.
- [`docs/contract.md` L44-L74](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/docs/contract.md?plain=1#L44-L74): run folders and local `--run`. Changes.
- [`docs/contract.md` L14216-L14219](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/docs/contract.md?plain=1#L14216-L14219): stop selects a run in the clone. Changes.
- [`docs/contract.md` L14315-L14321](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/docs/contract.md?plain=1#L14315-L14321): resume. Changes.
- [`docs/contract.md` L33053-L33090](https://github.com/mentimeter/adlc-next/blob/847fef7719cfe896353e1463636de76c21c23295/docs/contract.md?plain=1#L33053-L33090): the repository list. Changes: names the run lookup as a reader.

### Changes

- `crates/adlc-core/src/state.rs`: a new lookup takes a run id that passes `is_ticket_id`. It reads `<common dir>/adlc-next/runs/<ID>/state.json` in each entry of the configured repository list, after the current repository. It writes nothing. It returns the working tree that checks out the run's branch, else the clone's main working tree. Not found, it returns `unknown-run` naming the current repository, if any, and the list path. Check 1, Check 6, Check 8, Check 9.
- `crates/adlc-next/src/cli.rs`: for `stop`, `status`, `why`, `report`, `resume`, `reopen` and `artifacts` without `--remote`, when the id is not in the current repository or there is none, the verb runs with the found working tree as its folder. `stop` and `engine()` use that folder instead of `current_dir`. Check 1 to Check 5, Check 7.
- `docs/contract.md`: the run folders, stop and resume sections and the repository list section gain the lookup rule. No check: docs.

### Implementation choices

- Reuse the personal repository list, not a new index. Its code, lock and path rules exist, and `start` already writes it.
- Keep the shared `unknown_run` text, so other refusals do not change. The lookup owns its own not-found refusal.

### Test plan

- Test: `crates/adlc-next/tests/cli/cli.rs`. Each row sets the list variable to a list in the test folder, or sets `XDG_STATE_HOME` for the personal-list row. Terminal rows use the existing `script` helper.
- Test: `crates/adlc-next/tests/lifecycle/stop.rs`.
- Unchanged: the `--remote` forms take no local lookup.
  - `crates/adlc-next/tests/owner/remote_decision.rs`
- Unchanged: the shared `unknown_run` refusal and the `feedback` lookup keep their text.
  - `crates/adlc-next/tests/cli/feedback.rs`
  - `crates/adlc-next/tests/retroactive/retroactive.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next --test cli stop_finds_a_run_from_another_repository`
Check 2: `cargo nextest run -p adlc-next --test cli stop_finds_a_run_from_outside_any_repository`
Check 3: `cargo nextest run -p adlc-next --test lifecycle resolves_this_branch_or_explicit_id_from_another_worktree`
Check 4: `cargo nextest run -p adlc-next --test cli read_verbs_find_a_run_from_another_repository`
Check 5: `cargo nextest run -p adlc-next --test cli resume_and_reopen_find_a_run_from_another_repository`
Check 6: `cargo nextest run -p adlc-next --test cli unknown_run_names_the_places_searched`
Check 7: `cargo nextest run -p adlc-next --test cli temporary_run_is_found_only_from_its_repository`
Check 8: `cargo nextest run -p adlc-next --test cli lookup_leaves_the_other_run_folder_unchanged`
Check 9: `cargo nextest run -p adlc-next --test cli lookup_outside_the_repository_takes_only_a_run_id`
Check 10: `cargo nextest run -p adlc-next --test owner remote_decision`
