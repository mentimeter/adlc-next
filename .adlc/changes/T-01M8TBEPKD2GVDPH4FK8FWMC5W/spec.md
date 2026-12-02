# Add adlc-next stats for cost and yield per check

## Intent

Show the cost and yield of each judgment check from the evidence of past runs ([#233](https://github.com/mentimeter/adlc-next/issues/233)).

- A judgment check is a paid model call. Its yield decides whether it stays in the recommended set.
- The core already writes one spend line per model call, with the check's id and its item count.
- People need one read-only command that sums these lines per check.

The command only reads local files. It writes nothing and sends nothing off the machine.

## Done when

1. `adlc-next stats` prints one row per check with runs, calls, cost, items raised and items acted on; a test proves the sums over open and archived runs.
2. With no check lines, `adlc-next stats` prints `no check has run` and exits 0; a test proves it.
3. A malformed spend line makes `adlc-next stats` exit 1 and name the file and line; a test proves it.
4. Help and shell completion list `stats`; the verb table test passes.

## Behavior choices

- New verb `adlc-next stats`. It takes no arguments, no `--session` and no `--run`. Other arguments are a usage error.
- The rows are in check-id order. The columns are `check`, `runs`, `calls`, `cost_usd`, `items` and `acted_on`.
- `acted_on` prints `-` for every check. No evidence records it yet.
- A cost of `null` in a line adds nothing to the sum. The cost cell then ends with `+`, which means "at least".
- An `items` value of `null` (an unusable reply) counts as a call and adds no items.
- Lines without a `check` field are other model calls. The command skips them, but each line must still be a JSON object.
- Outside a git working tree, the command refuses and names the next action.

## Out of scope

- A `--json` output and filters by date or run.
- Deriving items acted on from questions or review evidence.
- Lists of repeated review findings.
- Sending statistics off the machine.

---

## Appendix

### Changes

- New module `crates/adlc-core/src/stats.rs`: `collect(common_dir) -> Result<Vec<Row>, StatsError>` and `render(rows) -> String`.
- It reads `<common>/adlc-next/runs/*/spend.jsonl` and `<common>/adlc-next/archive/*/spend.jsonl`. A missing `runs` or `archive` folder, or a run without `spend.jsonl`, is not an error. Symlinked run folders are skipped, as the archive code refuses links.
- `runs` counts distinct run folder names per check.
- A check line is malformed when: the line is not a JSON object, `check` is not a non-empty string, `items` is not a non-negative integer or `null`, or `cost_usd` is missing or not a finite non-negative number or `null`. A non-check line is malformed only when it is not a JSON object. Error text: `adlc-next: <path>:<line>: <reason>. Fix or move the file, then run adlc-next stats again.`
- Cost prints with four decimals.
- `crates/adlc-core/src/cli.rs`: dispatch `stats` before eval setup, like `runs`. No engine and no run lock. Scrub output with `adlc_evidence::scrub`.
- `crates/adlc-core/src/verbs.rs`: add the `stats` verb with help text.
- `docs/contract.md` §7.1: new section "Cost and yield per check: `adlc-next stats`".
- `conformance/vectors/run-state/stats.jsonl`: vectors of spend lines and the expected rows. Register the file in `crates/adlc-conformance/src/schema.rs` if the schema list requires it.

### Implementation choices

- Standard library and `serde_json` only. No new dependency.
- Sum cost as `f64`; refuse a non-finite total like `spend::summary` does.
- Exit codes: 0 on success and on no checks, 1 on malformed or unreadable evidence, 2 on a usage error (the CLI's existing usage path).

### Test plan

- Test: `crates/adlc-core/tests/stats.rs`. It builds a scratch repository with synthetic run and archive folders.
  - `stats_sums_checks_over_runs_and_archive`: two runs and one archive; premortem and a second check; one `null` item count, one `null` cost; one non-check line. Asserts the rows and the `+` marker.
  - `stats_without_checks_says_so`: no runs folder, and a run with only non-check lines. Asserts `no check has run` and exit 0.
  - `stats_names_a_malformed_line`: a bad line on line 2. Asserts exit 1 and `spend.jsonl:2` in stderr.
  - `stats_reads_the_vectors`: runs each vector in `conformance/vectors/run-state/stats.jsonl`.
  - `stats_takes_no_arguments`: `stats extra` is a usage error with exit 2.
- The existing verb table test in `crates/adlc-core/src/verbs.rs` and `crates/adlc-core/tests/completion.rs` cover help and completion.

- Unchanged: `.github/scripts/main-watch.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/platforms-workflow.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/pr-intake-labels.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/pr-intake-mutation.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/pr-intake-review.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/pr-intake.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/shard-coverage.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `.github/scripts/wait-checks.test.ts`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/claude-code/test/hook.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/binary.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/confirmation-forward.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/judge-dispatch.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/model-base.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/nonce-capacity.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/nonce-forward.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/turn-identity.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/undo-integration.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/undo.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `adapters/opencode/test/usage.test.mjs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: `crates/adlc-conformance/tests/advisory_check_contract.rs`: shares only a generic word (json, session, schema or contract); the new verb does not touch CI scripts, adapters or advisory checks.
- Unchanged: other tests under `crates/adlc-core/tests/` that name `--json`, `--session` or `schema`: the new verb adds a dispatch branch and changes no existing verb.

### Checks

Check 1: `cargo test --offline -p adlc-core --test stats stats_sums_checks_over_runs_and_archive`
Check 2: `cargo test --offline -p adlc-core --test stats stats_without_checks_says_so`
Check 3: `cargo test --offline -p adlc-core --test stats stats_names_a_malformed_line`
Check 4: `cargo test --offline -p adlc-core --lib verbs`

End spec.
