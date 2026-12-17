# Decision: keep the mutation default; its cost is fixed setup, not mutant count

## Context

Mutation testing checks that tests catch faults. The core changes the code on the changed lines, one small change
(a mutant) at a time, and runs the tests. A mutant that the tests do not catch survives. A survivor often shows a
test that runs the code but asserts little, which is common in agent-written tests.

Mutation is also the slowest step. Most mutation code exists to make it faster, not to find more weak tests:
switched builds, related tests, coverage, parallel workers, rechecks and carried results. Nobody had measured how
much of that cost finds real gaps. This study measured that. It compared cheaper versions of mutation on real weak-test
gaps from this repository, with rules fixed before the study started.

Terms used below:

- **Weak tree**: a merged commit with its own test changes reverted. **Strong tree**: the commit as merged.
- **real-gap**: a mutant that survives on the weak tree and is killed on the strong tree. The commit's own tests
  closed a gap that the earlier tests left open.
- **real-gap line**: a distinct `(file, line)` with at least one real-gap mutant. Retention counts lines, so many
  mutants on one operator count once.
- **residual**: a mutant that survives on both trees.
- **Estimated step time**: the baseline `syntaxCheck`, the baseline test run and related-test discovery, plus the
  time of each mutant that a variant runs. The reference is the classic one-off `conformance mutate` request
  (`"switched": false`), not the full production step. Every time saving below uses this reference.

## Method

- **Checkout and tools.** Core binary built once from `ef57da6f`, the commit that adds `checksFirst`. Rust 1.95.0,
  Node 22.23.5, Linux x86_64. The packs are the built-in `rust` and `typescript` packs of that checkout.
- **Machines.** Two identical containers with 4 CPUs and 15 GiB each. Each ran one live request at a time. Both trees of
  a commit, and both halves of each comparison, ran in the same container. Stage times are pooled across the two
  containers.
- **Time used.** Setup took about 12 and 17 minutes. Live mutation wall time was 47.8 and 20.9 minutes, 68.7 minutes in
  total, against a cap of 120 minutes.
- **Requests.** 107 `mutate` and 71 `run-tests` requests. Table 1 lists each request with its last status. One `mutate` reply was an error (`0f2703bd4`, see Exclusions). One `run-tests` request was stopped when the driver restarted, and its crate was then skipped. The first two TypeScript fixture requests failed because the fixture copy had no `node_modules`. They ran again after `npm ci`. No request reached the
  900 s limit.
- **Changes to the plan.**
  - The 120-minute live cap was split across two containers.
  - The 45-request cap was lifted, so the time cap was the only limit on volume. Each 12-line chunk produced about
    1 mutant, so 45 requests could not reach the sample target. Commits were still taken in ranked order, and none
    was skipped for low yield.
  - A crate was skipped after one of its commits had a warm weak baseline over 20 s. `adlc-gate` (70–82 s) and
    `adlc-review` (26–44 s) never qualified. Corpus A therefore holds `adlc-mutator`, `adlc-ticket` and
    `adlc-models` commits only.
  - Older commits pin other dependency versions. The study fetched them before each offline warm build, as setup
    time.
- **Exclusions.** Commit `0f2703bd4` was dropped. Its weak tree removes a vector file that another crate's test
  reads, so the pack's baseline `syntaxCheck` failed. Commits whose weak tree failed `run-tests` were dropped before
  mutation, as the plan requires. The plan's request ids name every commit used.

## Measurement results

### Sample against the targets

| Target | Needed | Measured | Met |
|---|---:|---:|---|
| Corpus A commits | 10 | 19 | yes |
| Decided mutants (killed, survived or timeout) | 150 | 133 | **no** |
| real-gap lines | 25 | 41 | yes |

All candidate commits that qualified were measured. The decided-mutant target was missed, so every recommendation
below is provisional.

### Corpus A outcomes

| Class | Mutants |
|---|---:|
| real-gap | 60 |
| killed on both trees | 42 |
| residual | 30 |
| unviable | 4 |
| timeout | 1 |
| gap-timeout | 0 |
| anomaly (killed on weak, survived on strong) | 0 |

Mutation found real gaps often: 60 of 137 mutants (44%) survived the weak tests and were killed by the commit's own
tests.

**Residual adjudication.** 15 of the 30 residuals were sampled (every 2nd by sorted id) and read by hand, at most
90 s each:

| Label | Count | Typical reason |
|---|---:|---|
| unfixed-gap | 9 | A test could tell the mutant apart: a known-answer digest, a recorded command, a hook that is never called |
| arid | 4 | The mutant changes only which hint text a refusal shows |
| equivalent | 2 | A stale flag is always overwritten; a timing boundary that no test can arrange |
| unknown | 0 | |

So most residuals are not noise. They are gaps that even the merged tests leave open.

### Corpus H (history)

This repository has no saved run history: no `.git/adlc-next/runs` and no `refs/adlc/*`. Cohorts `H0`, `H1` and `H2`
are all empty, so there are no totals to reconcile and no survivor transitions to count. The only history is two
committed explanation files under `.adlc/changes/`. They hold 13 explanations, all for `nullish-to-or` mutants in a
TypeScript script.

### Corpus S (fixtures)

The Rust fixture's `hollow` test lets 37 of 38 mutants survive, and its `strong` test kills all 38. The TypeScript
fixture gives 34 of 34 and 34 of 34. The TypeScript fixture runs `node --test` and has no `??`. It therefore measures
neither the related-test or switched paths nor `nullish-to-or`.

On the fixtures, `C1` keeps 10 of 10 real-gap lines and saves 51% of estimated step time. Fixture lines carry many
mutants each, so per-line selection removes more there than on real commits.

### Removable machinery by variant

| Variant | Could remove or freeze |
|---|---|
| `A0`, `A3-ror`, `A4-min` | Nothing. These change rules, not machinery. |
| `A1-line`, `A2-site`, `C1`, `C2a` | Nothing directly. Fewer mutants lower the pressure to extend `M-par` and `M-switch`. |
| `A5-stop`, `C2b` | Part of `M-gate` (cap of 10 explanations, runaway pause) |
| `B1-checks` | `M-related-mutation` (mutation-only related baselines and dispatch) |
| `B2-switch` | The classic fallback, if `M-switch` (about 3,060 LOC) were always available |
| `B4-cover` | `M-cover` (about 595 LOC), if it were used as a signal only |
| `G1-warn` | `M-gate` (explanations, cap of 10, runaway pause, handover) |

`M-par` is about 700 LOC and `M-recheck` about 370 LOC. No variant qualified, so none of them is removed.

Notes on the tables:

- Table 1 lists every request.
- Table 3's stage rows pool all `mutate` replies. Its path and tests rows count mutants over all replies, including
  strong-tree, narrow and switched requests. A one-off classic request leaves `path` unset (`absent`).
- Times in Table 3 are observed wall times. Table 4 shows estimated step times against the classic one-off reference.
- No TypeScript related or switched path was measured.

### Table 1: Corpus and requests

Corpus H: no saved runs, so `H0`, `H1` and `H2` each hold 0 runs and no request.

| Request | Corpus or check | Container | Op | Mutants | Wall time | Status |
|---|---|---|---|---:|---:|---|
| `A-f93675955-weak-rt1` | A | 1 | run-tests | – | 6 s | ok |
| `A-f93675955-weak-rt2` | A | 1 | run-tests | – | 6 s | ok |
| `A-f93675955-c0-weak` | A | 1 | mutate | 1 | 66 s | ok |
| `A-f93675955-c0-strong` | A | 1 | mutate | 1 | 24 s | ok |
| `A-f93675955-c1-weak` | A | 1 | mutate | 5 | 53 s | ok |
| `A-f93675955-c1-strong` | A | 1 | mutate | 5 | 53 s | ok |
| `A-f93675955-c2-weak` | A | 1 | mutate | 10 | 101 s | ok |
| `A-060fe9356-weak-rt1` | A | 2 | run-tests | – | 6 s | ok |
| `A-060fe9356-weak-rt2` | A | 2 | run-tests | – | 6 s | ok |
| `A-060fe9356-c0-weak` | A | 2 | mutate | 3 | 64 s | ok |
| `A-f93675955-c2-strong` | A | 1 | mutate | 10 | 91 s | ok |
| `A-060fe9356-c0-strong` | A | 2 | mutate | 3 | 20 s | ok |
| `A-060fe9356-c1-weak` | A | 2 | mutate | 7 | 59 s | ok |
| `A-963736955-weak-rt1` | A | 1 | run-tests | – | 82 s | ok |
| `A-060fe9356-c1-strong` | A | 2 | mutate | 7 | 27 s | ok |
| `A-060fe9356-c2-weak` | A | 2 | mutate | 6 | 60 s | ok |
| `A-963736955-weak-rt2` | A | 1 | run-tests | – | 82 s | ok |
| `A-060fe9356-c2-strong` | A | 2 | mutate | 6 | 27 s | ok |
| `A-269feb1c0-weak-rt1` | A | 2 | run-tests | – | 6 s | ok |
| `A-269feb1c0-weak-rt2` | A | 2 | run-tests | – | 6 s | ok |
| `A-269feb1c0-c0-weak` | A | 2 | mutate | 0 | 7 s | ok |
| `A-269feb1c0-c0-strong` | A | 2 | mutate | 0 | 7 s | ok |
| `A-15f932f0a-weak-rt1` | A | 1 | run-tests | – | 50 s | ok |
| `A-a4d531b39-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-a4d531b39-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-a4d531b39-c0-weak` | A | 2 | mutate | 2 | 40 s | ok |
| `A-15f932f0a-weak-rt2` | A | 1 | run-tests | – | 44 s | ok |
| `A-a4d531b39-c0-strong` | A | 2 | mutate | 2 | 11 s | ok |
| `A-e3b757fa9-weak-rt1` | A | 1 | run-tests | – | 5 s | ok |
| `A-e3b757fa9-weak-rt2` | A | 1 | run-tests | – | 5 s | ok |
| `A-e3b757fa9-c0-weak` | A | 1 | mutate | 0 | 6 s | ok |
| `A-e3b757fa9-c0-strong` | A | 1 | mutate | 0 | 7 s | ok |
| `A-e3b757fa9-c1-weak` | A | 1 | mutate | 1 | 67 s | ok |
| `A-e3b757fa9-c1-strong` | A | 1 | mutate | 1 | 27 s | ok |
| `A-b4177abab-weak-rt1` | A | 2 | run-tests | – | 1 s | ok |
| `A-b4177abab-weak-rt2` | A | 2 | run-tests | – | 1 s | ok |
| `A-0ad41af1c-weak-rt1` | A | 1 | run-tests | – | 74 s | ok |
| `A-1e57c6700-weak-rt1` | A | 2 | run-tests | – | 1 s | ok |
| `A-1e57c6700-weak-rt2` | A | 2 | run-tests | – | 1 s | ok |
| `A-776de0a6b-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-776de0a6b-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-5c914938d-weak-rt1` | A | 2 | run-tests | – | 15 s | ok |
| `A-5c914938d-weak-rt2` | A | 2 | run-tests | – | 15 s | ok |
| `A-0ad41af1c-weak-rt2` | A | 1 | run-tests | – | 78 s | ok |
| `A-394cd9ac7-weak-rt1` | A | 2 | run-tests | – | 15 s | ok |
| `A-394cd9ac7-weak-rt2` | A | 2 | run-tests | – | 15 s | ok |
| `A-394cd9ac7-c0-weak` | A | 2 | mutate | 1 | 57 s | ok |
| `A-394cd9ac7-c0-strong` | A | 2 | mutate | 1 | 26 s | ok |
| `A-a34dbbd35-weak-rt1` | A | 1 | run-tests | – | 16 s | error |
| `A-6f50a1b50-weak-rt1` | A | 1 | run-tests | – | 1 s | ok |
| `A-6f50a1b50-weak-rt2` | A | 1 | run-tests | – | 0 s | ok |
| `A-1a48cc222-weak-rt1` | A | 2 | run-tests | – | 5 s | ok |
| `A-1a48cc222-weak-rt2` | A | 2 | run-tests | – | 5 s | ok |
| `A-1a48cc222-c0-weak` | A | 2 | mutate | 0 | 6 s | ok |
| `A-63f416778-weak-rt1` | A | 1 | run-tests | – | 0 s | ok |
| `A-63f416778-weak-rt2` | A | 1 | run-tests | – | 0 s | ok |
| `A-63f416778-c0-weak` | A | 1 | mutate | 16 | 82 s | ok |
| `A-1a48cc222-c0-strong` | A | 2 | mutate | 0 | 6 s | ok |
| `A-1a48cc222-c1-weak` | A | 2 | mutate | 0 | 6 s | ok |
| `A-1a48cc222-c1-strong` | A | 2 | mutate | 0 | 6 s | ok |
| `A-1a48cc222-c2-weak` | A | 2 | mutate | 2 | 52 s | ok |
| `A-1a48cc222-c2-strong` | A | 2 | mutate | 2 | 30 s | ok |
| `A-63f416778-c0-strong` | A | 1 | mutate | 16 | 59 s | ok |
| `A-63f416778-c1-weak` | A | 1 | mutate | 8 | 30 s | ok |
| `A-63f416778-c1-strong` | A | 1 | mutate | 8 | 39 s | ok |
| `A-63f416778-c2-weak` | A | 1 | mutate | 1 | 22 s | ok |
| `B1-060fe9356-c0-strong-narrow` | B1-checks | 2 | mutate | 3 | 50 s | ok |
| `A-63f416778-c2-strong` | A | 1 | mutate | 1 | 22 s | ok |
| `B1-060fe9356-c1-strong-narrow` | B1-checks | 2 | mutate | 7 | 20 s | ok |
| `A-ac03a3a76-weak-rt1` | A | 1 | run-tests | – | 10 s | ok |
| `A-ac03a3a76-weak-rt2` | A | 1 | run-tests | – | 10 s | ok |
| `B1-060fe9356-c2-strong-narrow` | B1-checks | 2 | mutate | 6 | 19 s | ok |
| `A-49a40e48d-weak-rt1` | A | 1 | run-tests | – | 5 s | ok |
| `B1-a4d531b39-c0-strong-narrow` | B1-checks | 2 | mutate | 2 | 44 s | ok |
| `A-49a40e48d-weak-rt2` | A | 1 | run-tests | – | 5 s | ok |
| `A-49a40e48d-c0-weak` | A | 1 | mutate | 1 | 67 s | ok |
| `B1-269feb1c0-c0-strong-narrow` | B1-checks | 2 | mutate | 0 | 5 s | ok |
| `SW-a4d531b39-c0-weak` | switched | 2 | mutate | 2 | 14 s | ok |
| `SW-394cd9ac7-c0-weak` | switched | 2 | mutate | 1 | 29 s | ok |
| `A-49a40e48d-c0-strong` | A | 1 | mutate | 1 | 31 s | ok |
| `SW-060fe9356-c0-weak` | switched | 2 | mutate | 3 | 60 s | ok |
| `A-49a40e48d-c1-weak` | A | 1 | mutate | 9 | 80 s | ok |
| `SW-fixture-rust-hollow` | switched | 2 | mutate | 38 | 7 s | ok |
| `A-49a40e48d-c1-strong` | A | 1 | mutate | 9 | 110 s | ok |
| `A-49a40e48d-c2-weak` | A | 1 | mutate | 9 | 90 s | ok |
| `A-49a40e48d-c2-strong` | A | 1 | mutate | 9 | 113 s | ok |
| `A-49a40e48d-c3-weak` | A | 1 | mutate | 0 | 7 s | ok |
| `A-49a40e48d-c3-strong` | A | 1 | mutate | 0 | 7 s | ok |
| `A-966147442-weak-rt1` | A | 1 | run-tests | – | 5 s | ok |
| `A-966147442-weak-rt2` | A | 1 | run-tests | – | 5 s | ok |
| `A-966147442-c0-weak` | A | 1 | mutate | 1 | 62 s | ok |
| `A-4e474458a-weak-rt1` | A | 2 | run-tests | – | 73 s | ok |
| `A-966147442-c0-strong` | A | 1 | mutate | 1 | 27 s | ok |
| `A-4e474458a-weak-rt2` | A | 2 | run-tests | – | 70 s | ok |
| `A-966147442-c1-weak` | A | 1 | mutate | 9 | 82 s | ok |
| `A-966147442-c1-strong` | A | 1 | mutate | 9 | 85 s | ok |
| `A-1edbf1b08-weak-rt1` | A | 2 | run-tests | – | 26 s | ok |
| `A-1edbf1b08-weak-rt2` | A | 2 | run-tests | – | 26 s | ok |
| `A-8e6ff724e-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-8e6ff724e-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-8e6ff724e-c0-weak` | A | 2 | mutate | 2 | 41 s | ok |
| `A-966147442-c2-weak` | A | 1 | mutate | 0 | 8 s | ok |
| `A-966147442-c2-strong` | A | 1 | mutate | 0 | 6 s | ok |
| `A-8e6ff724e-c0-strong` | A | 2 | mutate | 2 | 15 s | ok |
| `A-8e6ff724e-c1-weak` | A | 2 | mutate | 1 | 13 s | ok |
| `A-17724546c-weak-rt1` | A | 1 | run-tests | – | 4 s | ok |
| `A-17724546c-weak-rt2` | A | 1 | run-tests | – | 4 s | ok |
| `A-17724546c-c0-weak` | A | 1 | mutate | 1 | 51 s | ok |
| `A-8e6ff724e-c1-strong` | A | 2 | mutate | 1 | 13 s | ok |
| `A-2896830de-weak-rt1` | A | 2 | run-tests | – | 43 s | ok |
| `A-17724546c-c0-strong` | A | 1 | mutate | 1 | 25 s | ok |
| `A-2896830de-weak-rt2` | A | 2 | run-tests | – | 43 s | ok |
| `A-17724546c-c1-weak` | A | 1 | mutate | 0 | 7 s | ok |
| `A-17724546c-c1-strong` | A | 1 | mutate | 0 | 6 s | ok |
| `A-17724546c-c2-weak` | A | 1 | mutate | 0 | 6 s | ok |
| `A-17724546c-c2-strong` | A | 1 | mutate | 0 | 6 s | ok |
| `A-17724546c-c3-weak` | A | 1 | mutate | 2 | 34 s | ok |
| `A-26aead6d5-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-26aead6d5-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-26aead6d5-c0-weak` | A | 2 | mutate | 10 | 112 s | ok |
| `A-17724546c-c3-strong` | A | 1 | mutate | 2 | 35 s | ok |
| `A-26aead6d5-c0-strong` | A | 2 | mutate | 10 | 97 s | ok |
| `A-596db9739-weak-rt1` | A | 1 | run-tests | – | 4 s | ok |
| `A-596db9739-weak-rt2` | A | 1 | run-tests | – | 4 s | ok |
| `A-596db9739-c0-weak` | A | 1 | mutate | 1 | 54 s | ok |
| `A-596db9739-c0-strong` | A | 1 | mutate | 1 | 22 s | ok |
| `A-0f2703bd4-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-0f2703bd4-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-0f2703bd4-c0-weak` | A | 2 | mutate | 0 | 9 s | error |
| `A-596db9739-c1-weak` | A | 1 | mutate | 0 | 6 s | ok |
| `A-0f2703bd4-c0-strong` | A | 2 | mutate | 1 | 18 s | ok |
| `A-596db9739-c1-strong` | A | 1 | mutate | 0 | 5 s | ok |
| `A-596db9739-c2-weak` | A | 1 | mutate | 2 | 26 s | ok |
| `A-5d5c5a6b0-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-5d5c5a6b0-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-5d5c5a6b0-c0-weak` | A | 2 | mutate | 3 | 45 s | ok |
| `A-596db9739-c2-strong` | A | 1 | mutate | 2 | 29 s | ok |
| `A-5d5c5a6b0-c0-strong` | A | 2 | mutate | 3 | 14 s | ok |
| `A-5d5c5a6b0-c1-weak` | A | 2 | mutate | 2 | 12 s | ok |
| `A-5d5c5a6b0-c1-strong` | A | 2 | mutate | 2 | 13 s | ok |
| `A-e09b6d0d7-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-e09b6d0d7-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-1dd79d31f-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-1dd79d31f-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-b5a77488e-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-b5a77488e-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-b5a77488e-c0-weak` | A | 2 | mutate | 4 | 42 s | ok |
| `A-bb8028b09-weak-rt1` | A | 1 | run-tests | – | 3 s | ok |
| `A-bb8028b09-weak-rt2` | A | 1 | run-tests | – | 3 s | ok |
| `A-380c489f3-weak-rt1` | A | 1 | run-tests | – | 1 s | ok |
| `A-380c489f3-weak-rt2` | A | 1 | run-tests | – | 1 s | ok |
| `A-380c489f3-c0-weak` | A | 1 | mutate | 9 | 95 s | ok |
| `A-b5a77488e-c0-strong` | A | 2 | mutate | 4 | 13 s | ok |
| `A-b5a77488e-c1-weak` | A | 2 | mutate | 0 | 1 s | ok |
| `A-b5a77488e-c1-strong` | A | 2 | mutate | 0 | 1 s | ok |
| `A-730009eb3-weak-rt1` | A | 2 | run-tests | – | 0 s | ok |
| `A-730009eb3-weak-rt2` | A | 2 | run-tests | – | 0 s | ok |
| `A-730009eb3-c0-weak` | A | 2 | mutate | 1 | 9 s | ok |
| `A-730009eb3-c0-strong` | A | 2 | mutate | 1 | 8 s | ok |
| `A-730009eb3-c1-weak` | A | 2 | mutate | 3 | 11 s | ok |
| `A-730009eb3-c1-strong` | A | 2 | mutate | 3 | 13 s | ok |
| `A-380c489f3-c0-strong` | A | 1 | mutate | 9 | 46 s | ok |
| `A-380c489f3-c1-weak` | A | 1 | mutate | 1 | 19 s | ok |
| `A-380c489f3-c1-strong` | A | 1 | mutate | 1 | 21 s | ok |
| `A-9f62b7d72-weak-rt1` | A | 1 | run-tests | – | 1 s | ok |
| `A-9f62b7d72-weak-rt2` | A | 1 | run-tests | – | 1 s | ok |
| `A-9f62b7d72-c0-weak` | A | 1 | mutate | 3 | 45 s | ok |
| `A-9f62b7d72-c0-strong` | A | 1 | mutate | 3 | 25 s | ok |
| `S-rust-weak` | S | 1 | mutate | 38 | 16 s | ok |
| `S-rust-strong` | S | 1 | mutate | 38 | 14 s | ok |
| `S-ts-weak` | S | 1 | mutate | 34 | 7 s | ok |
| `S-ts-strong` | S | 1 | mutate | 34 | 6 s | ok |
| `B3-63f416778-weak` | B3-plain | 1 | mutate | 20 | 142 s | ok |
| `B3-f93675955-weak` | B3-plain | 1 | mutate | 16 | 256 s | ok |
| `SW-380c489f3-c1-weak` | switched | 1 | mutate | 1 | 42 s | ok |
| `SW-63f416778-c2-weak` | switched | 1 | mutate | 1 | 81 s | ok |
| `SW-f93675955-c0-weak` | switched | 1 | mutate | 1 | 205 s | ok |
| `SW-fixture-rust-weak` | switched | 1 | mutate | 38 | 8 s | ok |

### Table 2: Yield by rule

**rust** (Corpus A and the Rust fixture)

| Rule | Generated | Killed | real-gap | gap-timeout | Residual | Unviable | Invalid | Timeout | Anomaly |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `add-to-subtract` | 4 | 2 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `and-to-or` | 13 | 4 | 5 | 0 | 4 | 0 | 0 | 0 | 0 |
| `eq-to-ne` | 12 | 5 | 5 | 0 | 2 | 0 | 0 | 0 | 0 |
| `false-to-true` | 12 | 0 | 4 | 0 | 7 | 1 | 0 | 0 | 0 |
| `gt-to-gte` | 3 | 0 | 2 | 0 | 1 | 0 | 0 | 0 | 0 |
| `gt-to-lt` | 3 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gt-to-lte` | 3 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-gt` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-lt` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-lte` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `integer-minus-one` | 9 | 1 | 8 | 0 | 0 | 0 | 0 | 0 | 0 |
| `integer-plus-one` | 10 | 1 | 8 | 0 | 1 | 0 | 0 | 0 | 0 |
| `integer-to-zero` | 7 | 1 | 6 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lt-to-gt` | 3 | 2 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lt-to-gte` | 3 | 2 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lt-to-lte` | 3 | 2 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `multiply-to-add` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `multiply-to-divide` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `ne-to-eq` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `negate-condition` | 17 | 9 | 8 | 0 | 0 | 0 | 0 | 0 | 0 |
| `negate-identifier-condition` | 3 | 1 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `or-to-and` | 3 | 2 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-early-return` | 4 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-not` | 11 | 4 | 7 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-statement` | 37 | 6 | 16 | 0 | 14 | 0 | 0 | 1 | 0 |
| `return-default` | 3 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 |
| `true-to-false` | 6 | 1 | 5 | 0 | 0 | 0 | 0 | 0 | 0 |

**typescript** (fixture only)

| Rule | Generated | Killed | real-gap | gap-timeout | Residual | Unviable | Invalid | Timeout | Anomaly |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `and-to-or` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gt-to-gte` | 2 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gt-to-lt` | 2 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gt-to-lte` | 2 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-gt` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-lt` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-lte` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `integer-minus-one` | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 |
| `integer-plus-one` | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 |
| `multiply-to-add` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `multiply-to-divide` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-early-return` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-not` | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `return-undefined` | 3 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 |
| `return-zero` | 3 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 |

### Table 3: Stage times

| Stage | Median | p90 | Replies |
|---|---:|---:|---:|
| `baselineMs` | 5 s | 8 s | 106 |
| `coverageMs` | 0 s | 0 s | 106 |
| `mutantsMs` | 5 s | 58 s | 106 |
| `recheckMs` | 0 s | 0 s | 106 |
| `relatedMs` | 0 s | 0 s | 106 |
| `switchedMs` | 0 s | 0 s | 106 |
| `syntaxMs` | 10 s | 43 s | 106 |
| `totalMs` | 26 s | 90 s | 106 |
| `workersMs` | 0 s | 0 s | 106 |

| Path | Tests | Outcome | Mutants |
|---|---|---|---:|
| absent | selected | killed | 249 |
| absent | selected | survived | 288 |
| absent | selected | timeout | 2 |
| absent | selected | unviable | 10 |
| classic | selected | killed | 1 |
| classic | selected | survived | 3 |
| classic | selected | unviable | 2 |
| switch | selected | killed | 1 |
| switch | selected | survived | 2 |

### Table 4: Variant comparison (Corpus A)

| Variant | real-gap lines kept | Wilson 95% LB | Mutants run | Not run | Time saved (one setup per commit) | Time saved (setup per request) | p50 / p90 (s) | Reference p50 / p90 (s) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `reference` | 41/41 (100%) | 91% | 137 | 0 | 0% | 0% | 41 s / 151 s | 41 s / 151 s |
| `A0` | 41/41 (100%) | 91% | 136 | 1 | 0% | 0% | 41 s / 151 s | 41 s / 151 s |
| `A1-rand-N5` (30 seeds) | median 22.0/41 (min 19, max 26) | – | – | – | 33% | 22% | – | – |
| `A1-rand-N10` (30 seeds) | median 33.0/41 (min 27, max 35) | – | – | – | 15% | 10% | – | – |
| `A1-rand-N20` (30 seeds) | median 40.0/41 (min 39, max 41) | – | – | – | 1% | 1% | – | – |
| `A1-rand-25pct` (30 seeds) | median 15.5/41 (min 12, max 22) | – | – | – | 41% | 27% | – | – |
| `A1-line` | 38/41 (93%) | 81% | 83 | 54 | 20% | 13% | 40 s / 104 s | 41 s / 151 s |
| `A1-line-N5` | 22/41 (54%) | 39% | 58 | 79 | 30% | 20% | 40 s / 75 s | 41 s / 151 s |
| `A1-line-N10` | 35/41 (85%) | 72% | 78 | 59 | 21% | 14% | 40 s / 99 s | 41 s / 151 s |
| `A1-line-N20` | 38/41 (93%) | 81% | 83 | 54 | 20% | 13% | 40 s / 104 s | 41 s / 151 s |
| `A2-site` | 39/41 (95%) | 84% | 127 | 10 | 5% | 3% | 41 s / 132 s | 41 s / 151 s |
| `A3-ror` | 39/41 (95%) | 84% | 127 | 10 | 5% | 3% | 41 s / 132 s | 41 s / 151 s |
| `A3-ror-nonullish` | 39/41 (95%) | 84% | 127 | 10 | 5% | 3% | 41 s / 132 s | 41 s / 151 s |
| `A4-min` | 38/41 (93%) | 81% | 117 | 20 | 7% | 5% | 41 s / 128 s | 41 s / 151 s |
| `A4-min-nonullish` | 38/41 (93%) | 81% | 117 | 20 | 7% | 5% | 41 s / 128 s | 41 s / 151 s |
| `A5-stop-K1` | 10/41 (24%) | 14% | 25 | 112 | 42% | 28% | 33 s / 63 s | 41 s / 151 s |
| `A5-stop-K3` | 21/41 (51%) | 36% | 55 | 82 | 31% | 20% | 40 s / 82 s | 41 s / 151 s |
| `A5-stop-K5` | 27/41 (66%) | 51% | 66 | 71 | 26% | 17% | 40 s / 99 s | 41 s / 151 s |
| `A5-stop-B60` | 33/41 (80%) | 66% | 78 | 59 | 22% | 15% | 40 s / 96 s | 41 s / 151 s |
| `A5-stop-B180` | 38/41 (93%) | 81% | 83 | 54 | 20% | 13% | 40 s / 104 s | 41 s / 151 s |
| `A5-stop-B300` | 38/41 (93%) | 81% | 83 | 54 | 20% | 13% | 40 s / 104 s | 41 s / 151 s |
| `C1` | 38/41 (93%) | 81% | 83 | 54 | 20% | 13% | 40 s / 104 s | 41 s / 151 s |
| `C2a` | 35/41 (85%) | 72% | 78 | 59 | 21% | 14% | 40 s / 99 s | 41 s / 151 s |
| `C2b` | 27/41 (66%) | 51% | 66 | 71 | 26% | 17% | 40 s / 99 s | 41 s / 151 s |
| `B1-checks` (live, strong tree) | 100% on weak by construction | – | 18 on 2 commits | – | not measured as a step saving: request wall time 4–49 s vs 7–27 s | – | – | – |
| `B2-switch` (live, weak tree) | 3/3 chunks eligible when run from inside the clone; 0/3 from outside it | – | 3 | 0 | negative on one-off requests: 42 / 81 / 205 s vs 19 / 22 / 66 s classic | – | – | – |
| `B3-plain` (live, weak tree) | outcomes equal on all 19 kept mutants | – | 36 | – | model differs by 51% and 21% (limit 25%): holds on 1 of 2 commits | – | – | – |
| `B4-cover` (live, switched runs) | 0 unreached lines found | – | 3 | – | no signal on this sample | – | – | – |
| `G1-warn` | not measurable offline | – | as reference | – | as reference | – | – | – |

### Reading the tables

- **Lean variants lose little, but save little.**
  - `C1` (`A3-ror`, then `A0`, then one mutant per line) runs 39% fewer mutants and keeps 38 of 41 real-gap lines.
    That is 93%, with a Wilson lower bound of 81%.
  - It saves only 20% of estimated step time with one setup per commit, and 13% with one setup per request.
- **Fixed setup dominates.** Per request, the median baseline `syntaxCheck` took 10 s (p90 43 s). The median baseline
  test run took 5 s, and the median mutant work 5 s. The median whole request took 26 s (p90 90 s). Removing mutants
  cannot remove the setup.
- **Ranking picks survivors that tell nothing.** On all 3 lines that `C1` loses, the top-ranked mutant survived on
  both trees, and a lower-ranked mutant was the real gap.
  - On 2 lines, the kept mutant was a boundary flip, and the real gap was the wider flip. One of those boundary flips
    was judged equivalent.
  - On the third line, the kept mutant only changed hint text.
- **Early stop loses gaps.** `A5-stop` and `C2b` drop 14 to 31 of the 41 real-gap lines.
- **Rule pruning is nearly free and nearly useless.**
  - `A3-ror` keeps 39 of 41 lines and saves 5%.
  - `A0` found 1 duplicate pair in 137 mutants. Its outcomes matched, so there are 0 outcome mismatches.
- **Narrow checks found no false survivors.** `B1-checks` covered 2 commits with 18 mutants. No mutant was killed by
  the full command and survived the narrow one, and no mutant was killed by the narrow command only. The sample is
  small.
- **The switched path does not pay off on one-off requests.**
  - From inside the clone, all 3 switched requests were `ready`, and every outcome matched the classic run.
  - Mutant time fell from 2.1 s to 0.1 s per mutant. The switched build added 7 to 120 s, so each request took longer
    than the classic one.
  - From outside the clone, the private source copy failed with "Cannot locate trusted git", and the run fell back to
    the classic path. The Rust fixture reply had no `switched` record.
  - The break-even point needs many mutants per build and was not measured here.
- **The time model holds on only one of two commits.** `B3-plain` reran the weak tree on only the lines that `C2a`
  keeps. Mutant outcomes were equal, but mutant time differed by 51% on one commit and 21% on the other (limit 25%).
  Short mutants are sensitive to build caching after a tree switch.

### Against the estimates made before the study

| Dimension | Estimate | Measured |
|---|---|---|
| Mutants run per change | 40–80% fewer | 39% fewer (`C1`), 43% fewer (`C2a`) |
| Step time | 50–80% lower | 20% lower (`C1`, one setup per commit), 13% (one setup per request) |
| real-gap retention | 90% or more | 93% (`C1`, lower bound 81%), 85% (`C2a`, lower bound 72%) |
| Maintenance surface | 2,000–5,000+ LOC frozen or retired | None. No variant qualified. |
| Noise from duplicates and equivalents | Fewer | `A0` pruned 1 mutant. 2 of 15 sampled residuals are equivalent and 4 arid. |

## Decision

No variant qualifies, so the current mutation default stays. The decision is provisional, because the sample has 133
decided mutants and the target was 150.

The pre-declared rule needs all of the following:

| Condition | Best candidate (`C1`) | Met |
|---|---|---|
| Sample target met | 133 of 150 decided mutants | no |
| At least 90% real-gap lines kept, lower bound at least 75% | 93%, lower bound 81% | yes |
| At least 50% estimated step time saved | 20% | no |
| Time model validated by `B3-plain` | 1 of 2 commits | no |
| Beats the reference at p50 and p90 | p50 40 s vs 41 s, p90 104 s vs 151 s | yes |
| At most 1 false-survivor line per 4 real-gap lines | 0 false survivors | yes |

The cost of mutation on a single-crate scope is mostly fixed setup. The hours-long runs that motivated this study come
from elsewhere: a scope that falls back to the whole-suite `test.command`, slow test suites (for example, `adlc-gate`
takes about 80 s for one baseline), and many changed lines. The follow-ups target those.

## Consequences

- Production code, packs, the contract and the vectors do not change.
- A reference implementation of `C1` for the Rust pack exists on a branch. The pilot follow-up uses it, so a future
  change can start from measured code.
- No acceleration subsystem (`M-switch`, `M-related-mutation`, `M-cover`, `M-par`, `M-recheck`) is retired. A lean
  default did not win, and this study did not measure their break-even at production scale.
- Signal-assisted `tests` review was not opened as a follow-up. Its condition, exhaustive mutation staying too slow,
  does not hold for scoped runs: the median request took 26 s.
- The study scripts and raw replies are kept on the `rafael/intelligent-franklin-9vxr07-study2` branch, for
  reproduction only.

## Follow-up issues

| Issue | Work |
|---|---|
| [#1916](https://github.com/mentimeter/adlc-next/issues/1916) | Run each mutant with its own scope's test command, never a silent whole-suite fallback |
| [#1917](https://github.com/mentimeter/adlc-next/issues/1917) | Keep per-attempt mutation telemetry: stage times, paths and survivor transitions |
| [#1918](https://github.com/mentimeter/adlc-next/issues/1918) | Shadow-pilot the lean mutation selection (`C1`) before changing the default |
| [#1919](https://github.com/mentimeter/adlc-next/issues/1919) | Reuse build's baseline `syntaxCheck` and test run in the mutation step |
| [#1920](https://github.com/mentimeter/adlc-next/issues/1920) | Measure TypeScript mutation value on real TypeScript changes |
| [#1921](https://github.com/mentimeter/adlc-next/issues/1921) | `conformance mutate`: switched copy fails when run outside the clone |
