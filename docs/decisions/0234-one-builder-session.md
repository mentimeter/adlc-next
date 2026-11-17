# One builder session

Issue #234, S5. The rules are in [contract §6](../contract.md#6-steps),
[§7.4](../contract.md#74-handoffs) and [§13](../contract.md#13-a-runs-state).

The builder dispatched at `test-first` continues into `build` only when `behavior-change`
is the run's only known signal when test-first passes. The core checks signals; planned scope is an unchecked claim
from the planner. Decision D1 therefore uses signals, not a file count or scope limit.
The packet reads the saved signals after test-first. Diff-based signals are checked only at build or later:
a sensitive path not known until then adds its steps but does not undo the join. The builder still returns before review.

The core names a builder only when `next`, `done` or `answer` from a direct child of the current holder adopts the run during
`test-first`, `build`, `static-checks` or `mutation`, unless the holder is already the builder.
An already named builder keeps its original naming step, even after handing back. Its children and descendants do not
replace it. Read-only requests do not name a builder. State stores the session as `builder` and its naming step as `builderStep`.
A builder that asks for next before its first done continues its assigned test-first or build work.
A non-joined run hands its test-first builder back at build; a fresh builder named at build continues there.
A builder continuing an existing-work build keeps that run's call-done-first brief.
A request from the main session still gets the normal dispatch. In every run, the builder
that passes build continues through static checks and mutation. Open questions, a wait
for someone else, or any other step tell it to return to the main agent. It never
dispatches reviewers for its own change.

This weakens the fresh-context rule: one context can write both the test and implementation.
The core still requires the failing test, checks its format and freezes the tests, config
and ticket before implementation can change. Build, static checks, mutation and the
`tests` reviewer keep their checks. The join changes no refusal, try limit or write permission.

Without a recorded parent, the core does not name a builder. Older state without `builder`
has none. Both keep the separate dispatches. A child that is itself the main agent can
be named if its parent held the run during a builder step; a driver must not adopt that run first.
