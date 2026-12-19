# Decision: keep the TypeScript mutation default; flag `nullish-to-or` for a follow-up

## Context

The [mutation strategy study](mutation-strategy.md) measured mutation value on Rust changes only. Its TypeScript data
came from a fixture that runs `node --test` and has no `??`. So it measured neither the `nullish-to-or` rule nor
TypeScript test cost on real code.

This study repeats that method on merged TypeScript changes of this repository: `.github/scripts`, `adapters` and
`apps`. It asks the same question: do cheaper versions of mutation keep the real gaps that weak tests leave? It also
measures the `nullish-to-or` rule on its own. The only mutation history in this repository is 13 committed
explanations, and all of them say a `nullish-to-or` mutant is equivalent.

Terms are as in the [mutation strategy study](mutation-strategy.md#context):

- **Weak tree**: a merged commit with its own test file changes reverted. **Strong tree**: the commit as merged.
- **real-gap**: a mutant that survives on the weak tree and is killed on the strong tree.
- **real-gap line**: a distinct `(file, line)` with at least one real-gap mutant. Retention counts lines.
- **residual**: a mutant that survives on both trees.
- **Estimated step time**: the baseline syntax check, the baseline test run and related-test discovery, plus the time
  of each mutant that a variant runs. The reference is the classic one-off `conformance mutate` request
  (`"switched": false`), not the full production step. Every time saving below uses this reference.

## Method

- **Checkout and tools.** Core binary built once from `81642d0` with
  `cargo build --release --locked -p adlc-core --bin adlc-next`. Node 24.24.0, pnpm 10.28.0, Linux x86_64, 4 CPUs.
  The pack is the built-in `typescript` pack of that checkout.
- **Clones.** One disposable full clone outside the checkout, with dependencies from `pnpm install --frozen-lockfile`.
  Both trees of a commit ran in that clone, one live request at a time.
- **Time used.** Setup took about 25 minutes. Live mutation wall time was 73.8 minutes, against a cap of 90 minutes.
  Time was the only limit on volume.
- **Test command per package.** Each request ran the package's whole unit test suite:

  | Package | Test command |
  |---|---|
  | `.github/scripts` | `node .github/scripts/run-tests.ts` |
  | `apps/site` | `node --test 'apps/site/scripts/*.test.ts'` |
  | `adapters/opencode` | A runner outside the clone that runs every `adapters/opencode/test/*.test.mjs` file except the two integration files that the Rust suite drives with a real core |

  No package uses Vitest or Jest, so the TypeScript pack's related-test and switched paths do not apply to any of
  them.
- **Corpus A.** Merged commits, newest first, that change 5 to 40 lines of non-test `*.ts` source in one package and
  also change that package's test files. Order: `.github/scripts`, then `apps/site`, then `adapters/opencode`, because
  the first two have fast suites. The weak tree reverts the commit's changed test files and helpers. A commit was kept
  when its weak tree passed `run-tests` twice and the second run took 20 s or less. Changed lines were split into
  requests of at most 12 lines.
- **Corpus N (added for `nullish-to-or`).** Corpus A had only 13 `??` sites on its changed lines. Corpus N takes other
  merged commits that add `??` to source lines and change the package's tests, with any amount of churn. Its
  `changed` lines are only the added lines that hold `??`. The same weak and strong method applies. It ran only the
  `.github/scripts` commits, because their suite takes about 3 s.
- **Corpus S.** The TypeScript fixture's `hollow` and `strong` vectors, as in the Rust study.
- **Corpus H.** No saved runs and no `refs/adlc/*` exist. The only history is two committed explanation files under
  `.adlc/changes/`.
- **Stop.** Corpus A stopped after its 16th ranked commit when the budget for it was used. One `run-tests` request of
  the 17th commit had already started; it is listed in Table 1 and not used.
- **Exclusions.** No `mutate` reply had `pending` mutants. Weak and strong replies always held the same mutant ids. The
  `apps/site` suite failed without mutants when it ran a second time in a tree left by an earlier run, so its
  narrow-check, switched and `B3-plain` requests returned an error. Those 4 replies are listed in Table 1 and not used.
- **Residual adjudication.** 18 residuals were read by Opus subagents, at most 90 s each: every 3rd `nullish-to-or`
  residual by sorted id (8), and every 11th other Corpus A residual (10).
- **Reproduction.** Scripts and raw replies are on the `rafael/mutation-typescript-study-1920-data` branch.

## Measurement results

### Sample against the targets

| Target | Needed | Measured | Met |
|---|---:|---:|---|
| Corpus A commits | 10 | 11 (8 with at least one mutant) | yes |
| Decided mutants (killed, survived or timeout) | 150 | 173 | yes |
| real-gap lines | 25 | 6 | **no** |

The real-gap target was missed by far, so every retention number below is provisional.

### Corpus A outcomes

| Class | Mutants |
|---|---:|
| real-gap | 18 |
| killed on both trees | 43 |
| residual | 107 |
| timeout on both trees | 5 |
| gap-timeout | 0 |
| unviable or invalid | 0 |
| anomaly (killed on weak, survived on strong) | 0 |

Real gaps are rare here: 18 of 173 mutants (10%), against 44% in the Rust study. Most mutants survive both trees.

**Residual adjudication.**

| Sample | equivalent | arid | unfixed-gap | unknown |
|---|---:|---:|---:|---:|
| 8 `nullish-to-or` residuals (Corpus A and N) | 7 | 1 | 0 | 0 |
| 10 other Corpus A residuals | 0 | 0 | 10 | 0 |

- Every sampled `nullish-to-or` residual is noise. The left side is a function, a value that is never `""`, or a string
  whose only falsy value equals the fallback. The arid one changes only an error hint.
- Every other sampled residual is a real gap that the merged tests leave open. Examples: an inverted `canPublish`
  check, a boundary on a wake delay, and a fail-closed check when Git discovery fails.

### The `nullish-to-or` rule

| Corpus | Mutants | real-gap | Killed on both | Residual |
|---|---:|---:|---:|---:|
| A | 2 | 0 | 0 | 2 |
| N | 22 | 1 | 0 | 21 |
| Total | 24 | 1 (4%, Wilson 95% interval 1–20%) | 0 | 23 |

- **real-gap rate**: 1 of 24 mutants (4%). The one real gap is on a line where the commit's own tests were the first
  tests of the file.
- **equivalent rate**: 7 of 8 sampled residuals are equivalent and 1 is arid (8 of 8 not a gap, Wilson lower bound
  68%).
- **History**: the 13 committed explanations (Corpus H) are all `nullish-to-or` equivalents in one script.
- **Effect on selection**: the rule is in tier 2 of the study's priority list. With one mutant per line, it is picked
  before `remove-not`, `or-to-and` and literal rules on the same line. In Corpus N, `C1` loses 4 of 7 real-gap lines,
  and on every lost line the kept mutant was a `nullish-to-or` residual.

### Corpus S (fixture)

The fixture's `hollow` test lets 34 of 34 mutants survive and its `strong` test kills all 34 (5 real-gap lines). `C1`
keeps 5 of 5 lines and saves 74% of estimated step time.

### Test cost per mutant

TypeScript cost is mutant time, not setup. The baseline syntax check took 1 s (median) and the baseline test run 3 s
(p90 12 s). A mutant runs the whole package suite with no early stop:

| Package | Mutant runs | Median time per mutant |
|---|---:|---:|
| `adapters/opencode` | 330 | 6.7 s (about 15 s on recent commits) |
| `.github/scripts` | 105 | 3.1 s |
| `apps/site` | 6 | 0.5 s |

The opencode adapter's `index.ts` packs many sites on one line: one 10-line commit made 70 mutants.

### Removable machinery by variant

| Variant | Could remove or freeze |
|---|---|
| `A0`, `A3-ror`, `A4-min` | Nothing. These change rules, not machinery. |
| `A1-line`, `A2-site`, `C1`, `C2a` | Nothing directly. |
| `A5-stop`, `C2b` | Part of `M-gate` (cap of 10 explanations, runaway pause) |
| `B1-checks` | `M-related-mutation`, for TypeScript |
| `B2-switch`, `B4-cover` | Not measurable: no package uses a switched runner |
| `G1-warn` | `M-gate` |

No variant qualified, so nothing is removed.

Notes on the tables:

- Table 1 lists every request. A `run-tests` row shows the verdict: a failed weak tree drops the commit.
- Table 3's stage rows pool all `mutate` replies without an error. Its path and tests rows count mutants over all
  replies. A one-off classic request leaves `path` unset (`absent`).
- Times in Table 3 are observed wall times. Table 4 shows estimated step times against the classic one-off reference.
- No TypeScript related-test or switched path was measured, because no package uses Vitest or Jest.

### Table 1: Corpus and requests

Corpus H: no saved runs, so `H0`, `H1` and `H2` each hold 0 runs and no request.

| Request | Corpus or check | Op | Mutants | Wall time | Status |
|---|---|---|---:|---:|---|
| `S-ts-weak` | S | mutate | 34 | 7 s | ok |
| `S-ts-strong` | S | mutate | 34 | 7 s | ok |
| `A-f57c7c363-weak-rt1` | A | run-tests | – | 4 s | passed |
| `A-f57c7c363-weak-rt2` | A | run-tests | – | 4 s | passed |
| `A-f57c7c363-c0-weak` | A | mutate | 0 | 4 s | ok |
| `A-f57c7c363-c0-strong` | A | mutate | 0 | 4 s | ok |
| `A-7d14a8e3b-weak-rt1` | A | run-tests | – | 3 s | failed (commit dropped) |
| `A-7d14a8e3b-weak-rt2` | A | run-tests | – | 4 s | failed (commit dropped) |
| `A-9dcb75fa7-weak-rt1` | A | run-tests | – | 3 s | failed (commit dropped) |
| `A-9dcb75fa7-weak-rt2` | A | run-tests | – | 3 s | failed (commit dropped) |
| `A-31a7e74f6-weak-rt1` | A | run-tests | – | 3 s | passed |
| `A-31a7e74f6-weak-rt2` | A | run-tests | – | 3 s | passed |
| `A-31a7e74f6-c0-weak` | A | mutate | 0 | 4 s | ok |
| `A-31a7e74f6-c0-strong` | A | mutate | 0 | 4 s | ok |
| `A-64a9c4766-weak-rt1` | A | run-tests | – | 3 s | passed |
| `A-64a9c4766-weak-rt2` | A | run-tests | – | 3 s | passed |
| `A-64a9c4766-c0-weak` | A | mutate | 0 | 4 s | ok |
| `A-64a9c4766-c0-strong` | A | mutate | 0 | 4 s | ok |
| `A-dae76a491-weak-rt1` | A | run-tests | – | 0 s | passed |
| `A-dae76a491-weak-rt2` | A | run-tests | – | 0 s | passed |
| `A-dae76a491-c0-weak` | A | mutate | 2 | 2 s | ok |
| `A-dae76a491-c0-strong` | A | mutate | 2 | 5 s | ok |
| `A-dae76a491-c1-weak` | A | mutate | 1 | 2 s | ok |
| `A-dae76a491-c1-strong` | A | mutate | 1 | 8 s | ok |
| `A-c2a0589b2-weak-rt1` | A | run-tests | – | 16 s | failed (commit dropped) |
| `A-c2a0589b2-weak-rt2` | A | run-tests | – | 16 s | failed (commit dropped) |
| `A-e375e4bb8-weak-rt1` | A | run-tests | – | 15 s | passed |
| `A-e375e4bb8-weak-rt2` | A | run-tests | – | 15 s | passed |
| `A-e375e4bb8-c0-weak` | A | mutate | 26 | 410 s | ok |
| `A-e375e4bb8-c0-strong` | A | mutate | 26 | 428 s | ok |
| `A-e375e4bb8-c1-weak` | A | mutate | 0 | 16 s | ok |
| `A-e375e4bb8-c1-strong` | A | mutate | 0 | 16 s | ok |
| `N-6224e954b-weak-rt1` | N | run-tests | – | 4 s | failed (commit dropped) |
| `N-6224e954b-weak-rt2` | N | run-tests | – | 3 s | failed (commit dropped) |
| `N-55a3f198d-weak-rt1` | N | run-tests | – | 3 s | passed |
| `N-55a3f198d-weak-rt2` | N | run-tests | – | 3 s | passed |
| `N-55a3f198d-c0-weak` | N | mutate | 8 | 32 s | ok |
| `N-55a3f198d-c0-strong` | N | mutate | 8 | 30 s | ok |
| `N-4be434ccf-weak-rt1` | N | run-tests | – | 3 s | passed |
| `N-4be434ccf-weak-rt2` | N | run-tests | – | 3 s | passed |
| `N-4be434ccf-c0-weak` | N | mutate | 23 | 78 s | ok |
| `N-4be434ccf-c0-strong` | N | mutate | 23 | 141 s | ok |
| `N-e234fa02d-weak-rt1` | N | run-tests | – | 3 s | failed (commit dropped) |
| `N-e234fa02d-weak-rt2` | N | run-tests | – | 3 s | failed (commit dropped) |
| `N-308cfcb79-weak-rt1` | N | run-tests | – | 3 s | failed (commit dropped) |
| `N-308cfcb79-weak-rt2` | N | run-tests | – | 3 s | failed (commit dropped) |
| `N-2f5b70137-weak-rt1` | N | run-tests | – | 1 s | passed |
| `N-2f5b70137-weak-rt2` | N | run-tests | – | 2 s | passed |
| `N-2f5b70137-c0-weak` | N | mutate | 4 | 8 s | ok |
| `N-2f5b70137-c0-strong` | N | mutate | 4 | 16 s | ok |
| `N-ca4fdefca-weak-rt1` | N | run-tests | – | 1 s | passed |
| `N-ca4fdefca-weak-rt2` | N | run-tests | – | 1 s | passed |
| `N-ca4fdefca-c0-weak` | N | mutate | 1 | 2 s | ok |
| `N-ca4fdefca-c0-strong` | N | mutate | 1 | 4 s | ok |
| `N-5e480d3b6-weak-rt1` | N | run-tests | – | 0 s | passed |
| `N-5e480d3b6-weak-rt2` | N | run-tests | – | 0 s | passed |
| `N-5e480d3b6-c0-weak` | N | mutate | 16 | 3 s | ok |
| `N-5e480d3b6-c0-strong` | N | mutate | 16 | 11 s | ok |
| `N-5e480d3b6-c1-weak` | N | mutate | 1 | 1 s | ok |
| `N-5e480d3b6-c1-strong` | N | mutate | 1 | 2 s | ok |
| `A-d17c1bbdc-weak-rt1` | A | run-tests | – | 12 s | failed (commit dropped) |
| `A-d17c1bbdc-weak-rt2` | A | run-tests | – | 12 s | failed (commit dropped) |
| `A-a178a2c15-weak-rt1` | A | run-tests | – | 12 s | passed |
| `A-a178a2c15-weak-rt2` | A | run-tests | – | 12 s | passed |
| `A-a178a2c15-c0-weak` | A | mutate | 10 | 133 s | ok |
| `A-a178a2c15-c0-strong` | A | mutate | 10 | 134 s | ok |
| `A-44002f7ab-weak-rt1` | A | run-tests | – | 12 s | passed |
| `A-44002f7ab-weak-rt2` | A | run-tests | – | 12 s | passed |
| `A-44002f7ab-c0-weak` | A | mutate | 30 | 373 s | ok |
| `A-44002f7ab-c0-strong` | A | mutate | 30 | 381 s | ok |
| `A-81a174135-weak-rt1` | A | run-tests | – | 7 s | passed |
| `A-81a174135-weak-rt2` | A | run-tests | – | 7 s | passed |
| `A-81a174135-c0-weak` | A | mutate | 20 | 252 s | ok |
| `A-81a174135-c0-strong` | A | mutate | 20 | 250 s | ok |
| `A-1a181d698-weak-rt1` | A | run-tests | – | 2 s | failed (commit dropped) |
| `A-1a181d698-weak-rt2` | A | run-tests | – | 2 s | failed (commit dropped) |
| `A-66ae8e992-weak-rt1` | A | run-tests | – | 7 s | passed |
| `A-66ae8e992-weak-rt2` | A | run-tests | – | 7 s | passed |
| `A-66ae8e992-c0-weak` | A | mutate | 11 | 187 s | ok |
| `A-66ae8e992-c0-strong` | A | mutate | 11 | 188 s | ok |
| `A-e70a8c620-weak-rt1` | A | run-tests | – | 7 s | passed |
| `A-e70a8c620-weak-rt2` | A | run-tests | – | 7 s | passed |
| `A-e70a8c620-c0-weak` | A | mutate | 3 | 28 s | ok |
| `A-e70a8c620-c0-strong` | A | mutate | 3 | 28 s | ok |
| `A-ae783bcfe-weak-rt1` | A | run-tests | – | 4 s | passed |
| `A-ae783bcfe-weak-rt2` | A | run-tests | – | 4 s | passed |
| `A-ae783bcfe-c0-weak` | A | mutate | 70 | 300 s | ok |
| `A-ae783bcfe-c0-strong` | A | mutate | 70 | 456 s | ok |
| `A-18105b5c2-weak-rt1` | A | run-tests | – | 3 s | passed |
| `B1-e375e4bb8-c0-strong-narrow` | B1-checks | mutate | 26 | 27 s | ok |
| `B1-e375e4bb8-c1-strong-narrow` | B1-checks | mutate | 0 | 1 s | ok |
| `B1-a178a2c15-c0-strong-narrow` | B1-checks | mutate | 10 | 3 s | ok |
| `B1-dae76a491-c0-strong-narrow` | B1-checks | mutate | 0 | 2 s | error |
| `B1-dae76a491-c1-strong-narrow` | B1-checks | mutate | 0 | 2 s | error |
| `B1-ae783bcfe-c0-strong-narrow` | B1-checks | mutate | 70 | 223 s | ok |
| `SW-dae76a491-c0-weak` | switched | mutate | 0 | 2 s | error |
| `SW-55a3f198d-c0-weak` | switched | mutate | 8 | 37 s | ok |
| `SW-fixture-ts-weak` | switched | mutate | 34 | 7 s | ok |
| `B3-a178a2c15-weak` | B3-plain | mutate | 10 | 134 s | ok |
| `B3-dae76a491-weak` | B3-plain | mutate | 0 | 1 s | error |
| `B3-e70a8c620-weak` | B3-plain | mutate | 3 | 28 s | ok |

### Table 2: Yield by rule

**Corpus A**

| Rule | Generated | Killed | real-gap | gap-timeout | Residual | Unviable | Invalid | Timeout | Anomaly |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `add-to-subtract` | 5 | 4 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `and-to-or` | 12 | 3 | 0 | 0 | 9 | 0 | 0 | 0 | 0 |
| `false-to-true` | 8 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 |
| `gt-to-gte` | 2 | 1 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `gt-to-lt` | 2 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gt-to-lte` | 2 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-gt` | 3 | 1 | 0 | 0 | 2 | 0 | 0 | 0 | 0 |
| `gte-to-lt` | 3 | 1 | 0 | 0 | 2 | 0 | 0 | 0 | 0 |
| `gte-to-lte` | 3 | 1 | 0 | 0 | 2 | 0 | 0 | 0 | 0 |
| `integer-minus-one` | 12 | 1 | 3 | 0 | 8 | 0 | 0 | 0 | 0 |
| `integer-plus-one` | 17 | 4 | 3 | 0 | 10 | 0 | 0 | 0 | 0 |
| `lte-to-gt` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lte-to-gte` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lte-to-lt` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `ne-to-eq` | 3 | 1 | 0 | 0 | 2 | 0 | 0 | 0 | 0 |
| `nullish-to-or` | 2 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 |
| `or-to-and` | 21 | 2 | 3 | 0 | 15 | 0 | 0 | 1 | 0 |
| `remove-early-return` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-not` | 16 | 4 | 1 | 0 | 10 | 0 | 0 | 1 | 0 |
| `return-undefined` | 10 | 2 | 1 | 0 | 6 | 0 | 0 | 1 | 0 |
| `return-zero` | 10 | 2 | 1 | 0 | 6 | 0 | 0 | 1 | 0 |
| `strict-eq-to-ne` | 16 | 4 | 1 | 0 | 11 | 0 | 0 | 0 | 0 |
| `strict-ne-to-eq` | 6 | 1 | 0 | 0 | 4 | 0 | 0 | 1 | 0 |
| `subtract-to-add` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `true-to-false` | 15 | 3 | 5 | 0 | 7 | 0 | 0 | 0 | 0 |

**Corpus N**

| Rule | Generated | Killed | real-gap | gap-timeout | Residual | Unviable | Invalid | Timeout | Anomaly |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `add-to-subtract` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `and-to-or` | 4 | 1 | 2 | 0 | 1 | 0 | 0 | 0 | 0 |
| `gte-to-gt` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `gte-to-lt` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `gte-to-lte` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `integer-minus-one` | 4 | 0 | 1 | 1 | 2 | 0 | 0 | 0 | 0 |
| `integer-plus-one` | 4 | 0 | 1 | 0 | 3 | 0 | 0 | 0 | 0 |
| `lt-to-gt` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lt-to-gte` | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `lt-to-lte` | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 |
| `nullish-to-or` | 22 | 0 | 1 | 0 | 21 | 0 | 0 | 0 | 0 |
| `or-to-and` | 2 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `remove-not` | 5 | 0 | 4 | 0 | 1 | 0 | 0 | 0 | 0 |
| `strict-eq-to-ne` | 3 | 0 | 1 | 0 | 2 | 0 | 0 | 0 | 0 |
| `subtract-to-add` | 2 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 |

**Corpus S (fixture)**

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
| `baselineMs` | 3 s | 12 s | 48 |
| `cleanupMs` | 0 s | 0 s | 48 |
| `coverageMs` | 0 s | 0 s | 48 |
| `mutantsMs` | 11 s | 360 s | 48 |
| `recheckMs` | 0 s | 0 s | 48 |
| `relatedMs` | 0 s | 0 s | 48 |
| `switchedMs` | 0 s | 0 s | 48 |
| `syntaxMs` | 1 s | 1 s | 48 |
| `totalMs` | 16 s | 373 s | 48 |
| `workersMs` | 0 s | 0 s | 48 |

| Path | Tests | Outcome | Mutants |
|---|---|---|---:|
| absent | selected | killed | 209 |
| absent | selected | survived | 461 |
| absent | selected | timeout | 11 |

### Table 4: Variant comparison

**Corpus A**

| Variant | real-gap lines kept | Wilson 95% LB | Mutants run | Not run | Time saved (one setup per commit) | Time saved (setup per request) | p50 / p90 | Reference p50 / p90 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `reference` | 6/6 (100%) | 61% | 173 | 0 | 0% | 0% | 133 s / 372 s | 133 s / 372 s |
| `A0` | 6/6 (100%) | 61% | 173 | 0 | 0% | 0% | 133 s / 372 s | 133 s / 372 s |
| `A1-rand-N5` (30 seeds) | median 4.0/6 (min 2, max 6) | – | – | – | 74% | 74% | – | – |
| `A1-rand-N10` (30 seeds) | median 4.0/6 (min 3, max 6) | – | – | – | 52% | 51% | – | – |
| `A1-rand-N20` (30 seeds) | median 5.0/6 (min 4, max 6) | – | – | – | 26% | 25% | – | – |
| `A1-rand-25pct` (30 seeds) | median 3.0/6 (min 1, max 5) | – | – | – | 71% | 70% | – | – |
| `A1-line` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `A1-line-N5` | 3/6 (50%) | 19% | 32 | 141 | 76% | 76% | 40 s / 79 s | 133 s / 372 s |
| `A1-line-N10` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `A1-line-N20` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `A2-site` | 6/6 (100%) | 61% | 136 | 37 | 19% | 19% | 113 s / 264 s | 133 s / 372 s |
| `A3-ror` | 6/6 (100%) | 61% | 149 | 24 | 9% | 9% | 133 s / 361 s | 133 s / 372 s |
| `A3-ror-nonullish` | 6/6 (100%) | 61% | 147 | 26 | 10% | 10% | 133 s / 348 s | 133 s / 372 s |
| `A4-min` | 6/6 (100%) | 61% | 106 | 67 | 33% | 32% | 46 s / 228 s | 133 s / 372 s |
| `A4-min-nonullish` | 6/6 (100%) | 61% | 104 | 69 | 34% | 34% | 46 s / 228 s | 133 s / 372 s |
| `A5-stop-K1` | 1/6 (17%) | 3% | 9 | 164 | 91% | 90% | 14 s / 24 s | 133 s / 372 s |
| `A5-stop-K3` | 3/6 (50%) | 19% | 24 | 149 | 84% | 83% | 19 s / 49 s | 133 s / 372 s |
| `A5-stop-K5` | 3/6 (50%) | 19% | 36 | 137 | 76% | 75% | 40 s / 91 s | 133 s / 372 s |
| `A5-stop-B60` | 3/6 (50%) | 19% | 33 | 140 | 76% | 75% | 40 s / 79 s | 133 s / 372 s |
| `A5-stop-B180` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `A5-stop-B300` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `C1` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `C2a` | 3/6 (50%) | 19% | 38 | 135 | 75% | 74% | 40 s / 91 s | 133 s / 372 s |
| `C2b` | 3/6 (50%) | 19% | 36 | 137 | 76% | 75% | 40 s / 91 s | 133 s / 372 s |

| Live check | Result | Time |
|---|---|---|
| `B1-checks` (strong tree, command runs only the commit's changed test files) | 3 commits, 106 mutants. 18 mutants on 7 lines were killed by the full suite and survived the narrow one. The same 3 commits hold 4 real-gap lines. 0 mutants were killed by the narrow command only. | Mutant time fell from 411 s to 24 s, 120 s to 2 s, and 447 s to 218 s |
| `B2-switch` | Not available. Requests with `"switched": true` from inside the clone returned no `switched` record and ran the classic path. `node --test` has no switched form. | Same as classic |
| `B3-plain` (weak tree, only the lines that `C2a` keeps) | Outcomes equal on all 13 mutants | Mutant time differed by 0.7% and 0.8% (limit 25%): the time model holds on 2 of 2 commits |
| `B4-cover` | Not measurable: no switched run, so no reach map | – |
| `G1-warn` | Not measurable offline | As reference |

**Corpus N** (`??` lines only)

| Variant | real-gap lines kept | Wilson 95% LB | Mutants run | Not run | Time saved (one setup per commit) | Time saved (setup per request) | p50 / p90 | Reference p50 / p90 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `reference` | 7/7 (100%) | 65% | 53 | 0 | 0% | 0% | 8 s / 77 s | 8 s / 77 s |
| `A0` | 7/7 (100%) | 65% | 53 | 0 | 0% | 0% | 8 s / 77 s | 8 s / 77 s |
| `A1-rand-N5` (30 seeds) | median 3.0/7 (min 1, max 4) | – | – | – | 57% | 57% | – | – |
| `A1-rand-N10` (30 seeds) | median 5.0/7 (min 3, max 7) | – | – | – | 35% | 35% | – | – |
| `A1-rand-N20` (30 seeds) | median 7.0/7 (min 6, max 7) | – | – | – | 8% | 8% | – | – |
| `A1-rand-25pct` (30 seeds) | median 3.0/7 (min 1, max 5) | – | – | – | 67% | 66% | – | – |
| `A1-line` | 3/7 (43%) | 16% | 22 | 31 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `A1-line-N5` | 3/7 (43%) | 16% | 14 | 39 | 74% | 74% | 7 s / 13 s | 8 s / 77 s |
| `A1-line-N10` | 3/7 (43%) | 16% | 19 | 34 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `A1-line-N20` | 3/7 (43%) | 16% | 22 | 31 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `A2-site` | 6/7 (86%) | 49% | 45 | 8 | 22% | 22% | 8 s / 64 s | 8 s / 77 s |
| `A3-ror` | 7/7 (100%) | 65% | 45 | 8 | 22% | 22% | 8 s / 65 s | 8 s / 77 s |
| `A3-ror-nonullish` | 6/7 (86%) | 49% | 23 | 30 | 39% | 38% | 2 s / 55 s | 8 s / 77 s |
| `A4-min` | 6/7 (86%) | 49% | 38 | 15 | 41% | 40% | 8 s / 42 s | 8 s / 77 s |
| `A4-min-nonullish` | 5/7 (71%) | 36% | 16 | 37 | 57% | 57% | 2 s / 33 s | 8 s / 77 s |
| `A5-stop-K1` | 1/7 (14%) | 3% | 5 | 48 | 83% | 83% | 4 s / 7 s | 8 s / 77 s |
| `A5-stop-K3` | 2/7 (29%) | 8% | 11 | 42 | 76% | 75% | 6 s / 13 s | 8 s / 77 s |
| `A5-stop-K5` | 3/7 (43%) | 16% | 14 | 39 | 74% | 74% | 7 s / 13 s | 8 s / 77 s |
| `A5-stop-B60` | 3/7 (43%) | 16% | 22 | 31 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `A5-stop-B180` | 3/7 (43%) | 16% | 22 | 31 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `A5-stop-B300` | 3/7 (43%) | 16% | 22 | 31 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `C1` | 3/7 (43%) | 16% | 22 | 31 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `C2a` | 3/7 (43%) | 16% | 19 | 34 | 74% | 73% | 7 s / 13 s | 8 s / 77 s |
| `C2b` | 3/7 (43%) | 16% | 14 | 39 | 74% | 74% | 7 s / 13 s | 8 s / 77 s |

### Reading the tables

- **Per-line selection saves time but loses half the gaps.** `C1` and `C2a` save 75% of estimated step time, but keep
  only 3 of 6 real-gap lines (Wilson lower bound 19%). In Corpus N they keep 3 of 7.
  - On dense lines, the top-ranked mutant is often a residual and a lower-ranked one is the real gap.
  - On `??` lines, the top-ranked mutant is the `nullish-to-or` residual.
- **Rule pruning keeps every gap but saves less than half.** `A4-min` keeps 6 of 6 lines and saves 33%. `A3-ror` keeps
  6 of 6 and saves 9%.
- **Early stop loses gaps.** `A5-stop` and `C2b` keep 1 to 3 of 6 lines.
- **Dropping `nullish-to-or` is nearly free on Corpus A and costs one gap on Corpus N.** `A3-ror-nonullish` keeps 6 of
  6 lines in Corpus A and 6 of 7 in Corpus N, where it saves 39%.
- **Narrow checks are fast and wrong too often.** `B1-checks` cut mutant time by up to 98%, but it made 7
  false-survivor lines against 4 real-gap lines. The limit is 1 per 4.
- **The time model holds.** Mutant time is additive here, because each mutant runs the same whole suite.

### Against the Rust study

| Dimension | Rust | TypeScript |
|---|---|---|
| Mutants that are real-gap | 44% | 10% |
| Sampled residuals that are unfixed gaps | 9 of 15 | 10 of 10 (other rules), 0 of 8 (`nullish-to-or`) |
| Where time goes | Fixed setup (baseline `syntaxCheck`) | Mutants (whole suite per mutant) |
| `C1` time saved | 20% | 75% |
| `C1` real-gap lines kept | 93% | 50% |

## Decision

No variant qualifies, so the TypeScript mutation default stays. This change sets no default. The decision is
provisional, because Corpus A has 6 real-gap lines and the target was 25.

| Condition | `C1` | `A4-min` | Met by either |
|---|---|---|---|
| Sample target met | 6 of 25 real-gap lines | 6 of 25 real-gap lines | no |
| At least 90% real-gap lines kept, lower bound at least 75% | 50%, lower bound 19% | 100%, lower bound 61% | no |
| At least 50% estimated step time saved | 75% | 33% | no |
| Time model validated by `B3-plain` | 2 of 2 commits | 2 of 2 commits | yes |
| Beats the reference at p50 and p90 | 40 s / 91 s vs 133 s / 372 s | 46 s / 228 s vs 133 s / 372 s | yes |
| At most 1 false-survivor line per 4 real-gap lines | 0 | 0 | yes |

The `nullish-to-or` rule is the clearest finding. Its survivors are almost always equivalent, and they cost
explanations and hide gaps under per-line selection. Dropping it outright still loses one gap in Corpus N, so the
change needs its own measurement first: [#1938](https://github.com/mentimeter/adlc-next/issues/1938).

## Consequences

- Production code, packs, the contract and the vectors do not change.
- [#1938](https://github.com/mentimeter/adlc-next/issues/1938) decides between dropping `nullish-to-or`, skipping
  sites where it is provably equivalent, or ranking it last. The [`nullish-to-or` note](mutation-nullish-to-or.md)
  records the measurement.
- A lean selection for TypeScript must not rank `nullish-to-or` first on a line. Per-line selection is not
  recommended for TypeScript on this evidence.
- On TypeScript, mutant time, not setup, sets the step time. A whole-suite command with no early stop costs one full
  suite per mutant. A narrow command is fast but made too many false survivors here.
- The open follow-ups of the [Rust study](mutation-strategy.md#follow-up-issues) still apply. They are not repeated
  here.

## Follow-up issues

| Issue | Work |
|---|---|
| [#1938](https://github.com/mentimeter/adlc-next/issues/1938) | Cut equivalent survivors from the `nullish-to-or` mutation rule |
