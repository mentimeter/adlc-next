# Decision: a Done-when outcome that only a person or a browser can see gets a manual check

## Context

Each [Done when](../glossary.md) outcome needs exactly one check in `### Checks`
([contract §4, "Check lines"](../contract.md#check-lines)). Some outcomes need a person or a browser, such as "the
focus ring shows on Tab and not on click". No command proves them, so the planner writes a command that cannot fail
when the outcome is false, such as a `grep` for a class name.

- The builder does not open a browser. A browser check is for its own use, and the run keeps no record of it
  ([No evidence files](../contract.md#no-evidence-files)).
- Reviewers accept the weak check. The `tests` reviewer brief has no rule for a check that cannot prove its outcome.
- An [evidence check](../contract.md#evidence-checks) (`Check N: pull-request: <record>`) fits a measurement that the
  description reports. It does not fit an outcome that someone must see in a running product.

The run must not add an owner wait after plan approval, and it must not hold the pull request for these outcomes. The
run keeps no screenshots, recordings or other evidence files.

## Terms

| Term | Meaning |
|---|---|
| **Manual check** | A check line that gives the steps and the expected result for a person or a browser, in place of a command. |
| **Command check** | A check line with a command in backticks. `build` runs it. |
| **Manual result** | What the agent that followed the steps reports: an outcome value and a short text of what it saw. |
| **Browser** | A harness tool that can open a page, act on it and read it, such as a browser MCP server. |

## Decision

### How a manual check is written

- The form is `Check N: manual: <steps> Expect: <result>`, with an optional `- ` before it. It is one line, not in
  backticks.
- `<steps>` says how to reach the behavior, such as the page and the keys to press. `<result>` says what a person sees
  when the outcome is true. Each part holds at least one letter or digit.
- A manual check counts as the one check of outcome N, the same as an evidence check. An outcome with two checks of
  any kind is refused.

`plan`, `questions` and `plan-approval` refuse a manual check when:

| Rule | Reason |
|---|---|
| `Expect:` is missing, or a part is empty | A person cannot tell a pass from a fail. |
| The line is longer than 400 characters | The approval shows it in full. Long steps belong in a test. |
| Two manual checks have the same text | The same rule as [Repeated checks](../contract.md#repeated-checks). |
| The spec has more than 3 manual checks | A manual check proves less than a test. Most outcomes need a command. |
| Only manual and evidence checks remain, and the ticket names `behavior-change` | The rule of evidence checks, extended. A change of behavior needs at least one command check. |
| The line holds a hidden character | The approval shows it, so the rule of [hidden characters](../contract.md#hidden-characters-above-the-line) applies. |

- The near-miss table of [Check lines](../contract.md#check-lines) gets one row: another spelling of `manual:`, such
  as `Manual:` or `manual -`, gives "a manual check is written `manual: <steps> Expect: <result>`".
- The approval covers each manual check, as it covers each evidence check
  ([What the approval covers](../contract.md#what-the-approval-covers)). The approval request lists them under
  `Checked by a person or a browser, not by a command`. Only a spec with manual checks adds a `manual:` part to the
  digest, so other digests stay the same.
- The planner brief says when to use one: only when the outcome is something a person sees or does in a running
  product, and no test that the repository can run proves it. When the repository has a component or browser test
  runner, the planner writes a test instead.

### Who runs it

The adapter reports a new capability, `browser`, at `start` ([Capabilities](../contract.md#capabilities)). It reports
it the same way as `approvalPage`: from the names of the tools that the harness registered. The core holds the rule,
and the adapter only forwards.

| Harness reports `browser` | At `build` | At `review` |
|---|---|---|
| Yes | After the command checks pass, the builder starts the product as the repository's docs say, follows each manual check and reports a manual result for each. | The `tests` reviewer reads the steps and the manual results. |
| No | The core records `not-run` with the reason `no browser`. No step waits. | The `tests` reviewer reads the steps only. |

- The builder runs the manual checks because it has the tools, the tree and a running product. Reviewers run as
  read-only subagents or through a provider with no tools, so they cannot open a browser.
- The builder must stop any server that it started before it calls `done`. It saves no file, and it never builds a
  page, a server or a script only for a check.
- A manual check has a time cap inside the step limit. A check that reaches the cap is `not-run` with the reason
  `time limit`.

`done` at `build` takes the manual results in a new `manualResults` field: one `{check, outcome, saw}` entry for each
manual check. `saw` is plain text of at most 500 characters. The core scrubs it like reviewer text and removes link
targets, so it cannot point at an image.

| `outcome` | Meaning | What `build` does |
|---|---|---|
| `seen` | The agent saw the expected result. | Records it. |
| `differs` | The agent saw something else. | The first time, refuses `done` like a failed check, with the next action to fix the code. The second time, records it and passes. |
| `not-run` | The agent could not follow the steps, with a reason. | Records it. |

So a manual check can refuse `done` once, and it never pauses the run for the owner. A `differs` result that stays is
an unmet outcome that the pull request shows. A later `build`, such as after a review fix, asks for the results
again.

### What the run records

- The `build` statement holds one `manual-check` evidence entry for each manual check:
  `{schema: "adlc.manual-check/1", check, tree, outcome, reason, saw, by}`. `tree` is the tree that the builder
  checked. `by` is `builder`.
- The run record and the run report list each manual check with its steps, its expected result and its latest result.
  A result from an older tree shows as "checked on an earlier commit".
- The core writes a `Manual checks` section in the pull request footer: one line for each manual check, with its
  outcome. A `not-run` check says that a person needs to follow the steps. A `differs` check says that the outcome is
  not met.
- The run saves no screenshot, recording or log. The rules of [No evidence files](../contract.md#no-evidence-files)
  do not change.

### How the `tests` reviewer flags a weak check

The [`tests` reviewer brief](../../crates/adlc-review/reviewers/tests.md) gets these rules. Each finding cites the
check line in the run's `spec.md`.

- Flag a command check that passes when its Done-when outcome is false. Examples: a search for a name, a class or a
  string in the source; a check that only builds, compiles or lints; a check that only proves that a file or a symbol
  exists. Name a test that runs the behavior, or a manual check when only a person or a browser can see the outcome.
- Flag a manual check that a test the repository can run would prove.
- Flag a manual check whose steps a person cannot follow from the spec, or whose expected result does not state the
  outcome.
- Flag a `seen` result whose `saw` text does not match the expected result.

The fixer may replace a weak command check with a test and a stronger command check, because the approval does not
cover command checks. A change from a command check to a manual check changes the approval digest. So that finding
is not fixed in the run: it goes to the pull request as a decision for the owner, with no wait in the run.

### Effect on the gate and the evidence

- The gate never refuses for a manual result. Manual results are agent reports, not proof.
- The gate verifies the new `manual:` part of the approval digest, so the gate and the core change in the same pull
  request.
- The status comment adds one notice line when a manual check is `not-run` or `differs`
  ([Reviews and missing capabilities](../contract.md#reviews-and-missing-capabilities)). It does not change the
  verdict.
- Mutation and the related-test preflight read only command checks, as for evidence checks.

## Consequences

- An outcome that needs a person or a browser gets an honest check, in place of a `grep` that cannot fail.
- On a harness with a browser, the builder checks the outcome on the built tree and finds some mistakes before
  review. The result is the builder's own report, so it is weaker than a test.
- On a harness without a browser, the pull request names the steps for a person. The run does not wait.
- The planner can use a manual check to skip a hard test. The count limit, the `behavior-change` rule and the
  `tests` reviewer limit this.

## Open questions

| Question | Proposed answer |
|---|---|
| Which tool names make the adapter report `browser`? | A short list in the core of known browser MCP tool prefixes. The adapter reports the names it sees. |
| Is a limit of 3 manual checks right? | Start with 3 and read the run records after a month. |
| Should a `differs` result open the pull request as a draft? | Yes, if the approve-once design opens a draft for an unmet approved outcome. Decide with that design. |
| May a manual check span more than one line? | No, for now. A check line is one line, and long steps belong in a test. |
| Should a fresh subagent, not the builder, run the manual checks? | Later. A separate browser subagent is more independent, but it needs its own running product. |
| Should the core refuse a check that only searches files that the run writes? | Not yet. Let the `tests` reviewer flag it first, then measure how often it is weak. |
| Should a pack rule with `verify: browser` use the same runner? | Yes, when the runner exists. Until then, the core still refuses `browser`. |

## Implementation plan

Each part is one pull request. Each one changes the contract with its vectors or tests.

1. The check form: parse `manual:` checks, the planning rules, the near-miss row, the approval list and the `manual:`
   digest part in the core and the gate, and the planner brief.
2. The `tests` reviewer rules for weak command checks and manual checks.
3. The record without a browser: `not-run` results, the `manual-check` evidence entry, the run report, the pull
   request footer section and the status comment notice.
4. The `browser` capability in both adapters, the `build` packet instruction, `manualResults` at `done` and the
   `differs` refusal.

Parts 1, 2 and 3 are useful without a browser. Part 4 depends on parts 1 and 3.
