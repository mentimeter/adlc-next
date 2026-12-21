# Decision: an outcome that a person must see gets a manual check, and the agent verifies it when it can

## Context

Each [Done when](../glossary.md) outcome needs one check ([Check lines](../contract.md#check-lines)). Some outcomes
are visual, such as "the focus ring shows on Tab and not on click". The planner then writes a check that cannot fail,
such as a `grep` for a class name, and reviewers accept it.

## Decision

**The form.** The planner writes `Check N: manual: <steps> Expect: <result>` for an outcome that no test the
repository can run proves. It is the one check of outcome N, like an
[evidence check](../contract.md#evidence-checks). The plan approval covers it, and a spec that changes behavior still
needs at least one command check.

**Who verifies.** At `build`, after the command checks pass, the builder verifies each manual check itself. It finds
a way to see the outcome in two ways, and both apply:

- A repository may name its verification tools in `.adlc/config.json`, as
  `verify.tools: [{"name": "<skill or command>", "purpose": "<one line>"}]`. It is a hint, not a limit.
- The builder also looks for a way itself: a skill, the repository's docs, a story in a component sandbox such as
  Storybook, or a dev-server script. A story is enough when the change is one component.

The builder reports one result for each check, with the tool or method that it used, such as "story `Button/Focus`"
or "browser skill, settings page". The core records that report and trusts it; no adapter capability is needed. A
reviewer reads the method to judge whether it proves the outcome.

| Result | Meaning | Effect on the pull request |
|---|---|---|
| `seen` | The builder saw the expected result. | None. |
| `differs` | It saw something else. `done` refuses once so that the builder can fix the code. | When it stays, the run finishes all other work and opens the pull request as a draft that names the unmet check. |
| `not-run` | It found no way to see the outcome, with the reason. | None. The pull request lists the steps for a person. |

A `differs` that stays is an approved outcome that was not met. So it holds the pull request a draft, the same as an
open design change ([Review: design changes](../contract.md#review-design-changes)). The run adds no owner wait.

**Visual proof.** When the builder verified a check visually, it saves a before and an after screenshot. The run's
evidence ref keeps them by digest, as it keeps the shots of `visual-check`. They go in the architecture tour artifact
([`pull-request`: architecture tour](../contract.md#pull-request-architecture-tour)):

- When the run makes a tour, the tour gets a section with the screenshots.
- When the run makes no tour, the core publishes a tour that holds only the screenshots.

The core inlines the images as `data:` URIs, as the visual diff does, and checks each digest. It accepts only the
images that the build result names. The builder captures only the app under change, with test data.

**What the run records.** The `build` statement holds each result, its method and its short text of what the
builder saw. The pull request footer lists the manual checks. The gate shows a notice and never refuses for a result.

**The `tests` reviewer** flags a command check that passes when its outcome is false, and a manual check that a test
could prove. A fix that turns a command check into a manual check changes the approved plan. So it goes to the pull
request for the owner, not to a wait in the run.

## Consequences

- [No evidence files](../contract.md#no-evidence-files) changes: the screenshots of a manual check are allowed, and
  only in the run's evidence ref and the tour. The repository still gets no image file.
- The result is the builder's own report. The screenshots let a reviewer check it.

## Implementation plan

1. The `manual:` form, its planning rules, the approval digest in the core and the gate, and the planner brief.
2. The `tests` reviewer rules.
3. `verify.tools`, the results and methods at `build`, the draft hold for `differs`, the footer list and the gate
   notice.
4. The screenshots in the evidence ref and the tour, including a tour that holds only them.
