# Honest mutation outcomes

Issue #78. The rules are in [contract §6](../contract.md#6-steps) and
[§11.1](../contract.md#111-language-pack).

A failed test command alone does not prove that tests caught a fault. A reported test failure proves the mutant
compiled and counts as killed without another compiler run. Accept libtest's nonzero failed-test count and Node's
TAP/spec assertion diagnostics within a failing test record. TAP `not ok` alone can describe a build/import failure.
Read only the current command's captured output, never stale result files. Unknown or truncated reports fall back to
the owning pack's `syntaxCheck`: a passing check counts as killed, a failed check gives the separate `unviable`
outcome. The unmutated source must first pass that check. Missing tools and checks that cannot decide refuse with a
next action. This avoids rebuilding viable mutants just to confirm an assertion failure already reported by tests.

For vitest, require exactly one `RUN  v` banner as the first non-empty captured line. Each failed test must show an
`AssertionError`; grouped test headers may share that diagnostic. The header count, `Failed Tests` count and `Tests`
failed count must agree. A failed-test count alone does not prove that the mutated file loaded: a dynamic import can
fail to transform inside a test. Ignore colour codes, but reject load, syntax and transform diagnostics, any
`Failed Suites` section, `Errors` summary or failed `Type Errors` summary. A mixed run with both a failed suite and
a failed test falls back to `syntaxCheck` on purpose.

Keep `invalid` for parse failures caught before execution. Keep unviable counts separate from killed counts rather
than inventing test coverage for code that cannot compile. Unviable mutants need no survivor explanation.

Save the baseline duration with the outcomes and include the binary version in their cache key. A resumed batch
must not repeatedly spend its budget on the same baseline. Record the actual per-mutant limit, and count timeouts
only when they received the full limit. Tests and viability checks share one deadline.

Recovery verifies the saved original hash and compares the current source to the saved mutant hash before writing. The
original bytes and journal are synced before mutation. Source writes replace a same-folder temporary file atomically.
The journal records its name so recovery removes an interrupted write's leftover file.
A later edit is not an interrupted mutant. An already restored file needs journal cleanup and normalization of any
future timestamp. Restore timestamps to the current time so mutation does not leave source files dated in the future.

## Known limits

- Approval does not bind `tests.required` or `tests.skipReason`. The core seals them from signals. Mutation reads
  the sealed ticket and preserves any later verified requirement. Approval binding is deferred to #145.
- TypeScript's `--noCheck` does not identify type-only errors. Those failures still count as killed.
- A rebuild can consume the full mutant limit before tests run. It counts as timeout, not proof of an assertion.
- When tests fail but classification exhausts the shared limit, the timeout counts as caught without a viability
  decision. It is not a compile failure or proof that a test assertion caught a viable mutant.
- Old-format recovery journals without hashes need manual recovery; they cannot prove which source bytes are safe to replace.
- Windows source replacement does not retry rename failures caused by another process holding the file open.
- A resumed run's baseline `syntaxCheck` can overrun the remaining batch budget before the first mutant starts.
- Command failure messages use Rust's Debug exit-status formatting rather than a plain exit code.

The Rust conformance vector and pack pinning tests are linked in [contract §6](../contract.md#6-steps).
