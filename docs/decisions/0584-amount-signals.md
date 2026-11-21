# Signals add work by risk and by amount

Status: Proposed. Issue #584. Owner approval is required before merge.

Replaces the first line of "What a run does" in [foundations](foundations.md).

## Context

Risk signals decide which steps a run gets. Nothing decides how much work a step does, and some files are asked
for a test that cannot prove anything. The runs in this repository and a sample of pull requests from a large
monorepo on the earlier tool show four gaps:

- A 3-line fix and a 1,500-line change in five files get the same steps.
- The `spec-diff` rule counts top-level folders. In a monorepo, `packages/a` and `packages/b` count as one module,
  so a large change rarely passes the limit.
- A version-only dependency bump raises `behavior-change`. The only failing test anyone can write pins the version
  from the lockfile and breaks on the next bump.
- A file that a build writes is treated as hand-written code: it raises `behavior-change`, is mutated and is
  reviewed in full.

The earlier tool solved this with tiers: one size, picked at the start, that set every limit. A tier is a guess made
before the diff exists. Lowering it removes checks, so the size dial is also a way around them.

## Decision

- **No tiers, no modes, no size dial.** Signals stay the only input to the steps, and they only add work. A change
  that grows gets more checks, never fewer ([contract §5](../contract.md#5-signals)).
- **Amount signals join risk signals.** `wide-change` is raised from the diff by changed lines, files and modules,
  where a module is the nearest folder with a package manifest. It adds the `spec-diff` reviewer, `split-offer` and
  `premortem` (#588).
- **A test is required only for a file that can hold behavior.** These need none:
  - docs (#587);
  - a version-only change to a dependency manifest, with or without its lockfile, at any version size (#585);
  - files the base branch marks `linguist-generated`, when the same diff also changes a file that is not generated
    (#586).

  The test command, the static checks and, for dependencies, the advisory check still run. A break shows up in an
  existing test.
- **Small changes get cheaper by making each step cost what the diff needs,** not by skipping a check. For example,
  a mutant runs only the tests that cover its file (#234).
- **Spec length is a fixed rule** (#581). It does not depend on a signal, because the planner can add signals and no
  diff exists at `plan`.

## Consequences

- `size` stays an internal summary. It also becomes `deep` with `wide-change`.
- Each rule ships with its contract text and conformance vectors in its own pull request.
- A generated file that changes alone may be a hand edit, so it is treated as code. A hand edit next to an unrelated
  change keeps the exemption; regenerating to compare byte for byte can come later as an opt-in.
- A dependency bump runs no advisory check until #183 builds one, and the run does not ask about it.
