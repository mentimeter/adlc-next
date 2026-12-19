# Decision: keep the `nullish-to-or` mutation rule; skip falsy fallbacks once a sample qualifies

## Context

The [TypeScript mutation study](mutation-strategy-typescript.md) found that the `nullish-to-or` rule of the
[TypeScript pack](../packs/typescript/rules.json) rarely finds a weak test. The rule changes `a ?? b` to `(a || b)`.
The two differ only when `a` is a falsy value that is not `null` or `undefined`, such as `0`, `false` or `""`.

- 24 `nullish-to-or` mutants: 1 real-gap, 0 killed, 23 residual.
- 8 sampled residuals: 7 equivalent and 1 arid. None is an unfixed gap.
- The rule is in tier 2. Under one-mutant-per-line selection, it is picked first on its line and hides real gaps from
  other rules on that line.

This note compares three changes on the same data. Terms (weak tree, strong tree, real-gap, real-gap line, residual)
are as in the [mutation strategy study](mutation-strategy.md#context).

## Options

| Option | Change |
|---|---|
| `drop` | Remove `nullish-to-or` from the pack. |
| `skip-falsy-fallback` | Make no mutant when the right side of `??` is `""`, `''`, an empty template string, `null`, `undefined` or `false`. |
| `lowest-tier` | Move the rule from tier 2 to tier 9, below every other rule. |

The issue also proposed to skip a left side "of a function type". A pack query sees syntax only, not types, so the
core cannot apply that condition. It is not measured.

`skip-falsy-fallback` can be a pack query with a text predicate on the right side, for example
`right: (_) @fallback (#not-match? @fallback "^(\"\"|''|``|null|undefined|false)$")`. This query was not run.

## Method

- **Data.** The saved weak and strong replies of the TypeScript study: Corpus A (11 commits, 173 mutants) and Corpus N
  (5 commits, 53 mutants, only the added lines that hold `??`). The raw replies are on the
  `rafael/mutation-typescript-study-1920-data` branch. No new live request was run.
- **Shadow run.** Each option removes or re-ranks mutants of the saved replies. The outcome of every kept mutant is
  its recorded outcome. `skip-falsy-fallback` reads the text after `??` in the mutant's `original`.
- **Two selections.**
  - `all`: every generated mutant runs. The shipped TypeScript pack has no `select`, so this is the production
    behaviour.
  - `per-line`: one mutant per file and line, ranked by tier, then column, then the SHA-256 of the id. This is step 4
    of the [mutant selection](../contract.md#mutation-mutant-selection) that the Rust pack runs in shadow mode.
- **Retention** counts real-gap lines, with the Wilson 95% lower bound. **Mutant time** is the sum of `ms` of the kept
  mutants. Setup time is the same for every option, so it is left out.

## Results

### Every `nullish-to-or` mutant

| Fallback (right side of `??`) | Mutants | real-gap | Residual | Skipped by `skip-falsy-fallback` |
|---|---:|---:|---:|---:|
| `""` | 13 | 0 | 13 | 13 |
| `null` | 2 | 0 | 2 | 2 |
| A function reference, such as `fetch` or `console.warn` | 4 | 0 | 4 | 0 |
| Another member or optional chain | 4 | 1 | 3 | 0 |
| `[]` | 1 | 0 | 1 | 0 |
| **Total** | 24 | 1 | 23 | 15 |

- The one real gap has a fallback that is another member (`x.databaseId ?? x.id`). `skip-falsy-fallback` keeps it.
- Of the 8 sampled residuals, 5 have a `""` or `null` fallback and are skipped. The 3 that stay are 2 function
  references (equivalent) and 1 optional chain (arid).
- After the skip, 8 `nullish-to-or` residuals stay, against 23 before.

### All mutants run (production behaviour)

| Option | Corpus A lines kept | Corpus N lines kept | A + N lines kept | Wilson 95% LB | Mutants | `nullish-to-or` residuals | Mutant time saved |
|---|---:|---:|---:|---:|---:|---:|---:|
| reference | 6/6 | 7/7 | 13/13 (100%) | 77% | 226 | 23 | – |
| `drop` | 6/6 | 6/7 | 12/13 (92%) | 67% | 202 | 0 | 2.4% |
| `skip-falsy-fallback` | 6/6 | 7/7 | 13/13 (100%) | 77% | 211 | 8 | 0.9% |
| `lowest-tier` | 6/6 | 7/7 | 13/13 (100%) | 77% | 226 | 23 | 0% |

On Corpus N alone, `skip-falsy-fallback` saves 13% of mutant time and `drop` saves 18%.

### One mutant per line

| Option | Corpus A lines kept | Corpus N lines kept | A + N lines kept | Wilson 95% LB | Mutants |
|---|---:|---:|---:|---:|---:|
| reference | 3/6 | 3/7 | 6/13 (46%) | 23% | 60 |
| `drop` | 3/6 | 5/7 | 8/13 (62%) | 36% | 44 |
| `skip-falsy-fallback` | 3/6 | 6/7 | 9/13 (69%) | 42% | 51 |
| `lowest-tier` | 3/6 | 6/7 | 9/13 (69%) | 42% | 60 |
| `skip-falsy-fallback` and `lowest-tier` | 3/6 | 6/7 | 9/13 (69%) | 42% | 51 |

- On Corpus N, `skip-falsy-fallback` and `lowest-tier` each recover 3 of the 4 lines that the rule hid.
- On Corpus A, no option changes retention. The lost lines there are on dense lines without `??`.

### Reading the results

- **`drop` loses the only real gap.** It is the cheapest change and removes all `nullish-to-or` noise, but its lower
  bound falls to 67%.
- **`skip-falsy-fallback` removes 15 of 23 residuals and loses no gap.** It keeps every real-gap line in both
  selections.
- **`lowest-tier` changes nothing today.** The TypeScript pack does not select, so a tier changes which mutants run
  only under a `select`. Under per-line selection it recovers as many lines as the skip.

## Decision

No option meets the [decision rule of the mutation strategy study](mutation-strategy.md#decision), so the pack does
not change.

| Condition | `drop` | `skip-falsy-fallback` | `lowest-tier` |
|---|---|---|---|
| Sample target of 25 real-gap lines | 13 | 13 | 13 |
| At least 90% real-gap lines kept | 92% | 100% | 100% |
| Wilson 95% lower bound at least 75% | 67% | 77% | 77% |
| At least 50% estimated step time saved | 2.4% | 0.9% | 0% |
| At most 1 false-survivor line per 4 real-gap lines | 0 | 0 | 0 |

- All three options miss the sample target and the time condition. `drop` also misses the lower bound.
- The time condition was made for cheaper mutation, not for a filter of equivalent mutants. The value of
  `skip-falsy-fallback` is fewer explanations, not less time. The decision rule does not measure explanations.

## Recommendation

- **Prefer `skip-falsy-fallback`.** It removes most of the noise and keeps every measured gap. Do not `drop` the rule.
- **Rank `nullish-to-or` last when the TypeScript pack gets a `select`.** Until then the tier has no effect.
- **Apply the skip when one of these holds:**
  - a TypeScript sample reaches 25 real-gap lines and the option keeps at least 90% of them, with a lower bound of at
    least 75%;
  - the owner decides that a filter which removes no measured real gap does not need the time condition.
- The change is one query in the [TypeScript pack](../packs/typescript/rules.json), with a
  [mutator vector](../conformance/vectors/mutator/) for each skipped and each kept fallback.

## Consequences

- Production code, packs, the contract and the vectors do not change.
- `nullish-to-or` survivors with a `""` or `null` fallback still need an explanation or a test.
