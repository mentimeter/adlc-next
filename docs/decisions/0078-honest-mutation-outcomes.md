# Honest mutation outcomes

Issue #78. The rules are in [contract §6](../contract.md#6-steps) and
[§11.1](../contract.md#111-language-pack).

A failed test command alone does not prove that tests caught a fault. The owning pack's `syntaxCheck` must pass
before the mutant counts as killed. A failed check gives the separate `unviable` outcome. The unmutated source must
first pass that check. Missing tools and checks that cannot decide refuse with a next action.

Keep `invalid` for parse failures caught before execution. Keep unviable counts separate from killed counts rather
than inventing test coverage for code that cannot compile. Unviable mutants need no survivor explanation.

Save the baseline duration with the outcomes and include the binary version in their cache key. A resumed batch
must not repeatedly spend its budget on the same baseline. Record the actual per-mutant limit, and count timeouts
only when they received the full limit. Tests and viability checks share one deadline.

Recovery verifies the saved original hash and compares the current source to the saved mutant hash before writing. The
original bytes and journal are synced before mutation. Source writes replace a same-folder temporary file atomically.
A later edit is not an interrupted
mutant. An already restored file needs only journal cleanup. Restore timestamps to the current time so mutation
does not leave source files dated in the future.

## Known limits

- Approval does not bind `tests.required` or `tests.skipReason`. The core seals them from signals. Mutation reads
  the sealed ticket and preserves any later verified requirement. Approval binding is deferred to #145.
- TypeScript's `--noCheck` does not identify type-only errors. Those failures still count as killed.
- A rebuild can consume the full mutant limit before tests run. It counts as timeout, not proof of an assertion.
- When tests fail but classification exhausts the shared limit, the timeout counts as caught without a viability
  decision. It is not a compile failure or proof that a test assertion caught a viable mutant.

The Rust conformance vector and pack pinning tests are linked in [contract §6](../contract.md#6-steps).
