# adlc-next

A tool that takes a code change from request to pull request. An AI agent does the work; a Rust core checks each step.
The OpenCode adapter is built, with Rust and TypeScript language packs. This is early software: start with a small
repository and review the result yourself.

**[Try a first change](docs/getting-started.md)** in OpenCode or OpenChamber connected to OpenCode.

Testing the pre-release? Start with the [tester guide](docs/testers.md).
Use the [`@adlc-next-report-issue` skill](docs/testers.md#when-something-breaks) to report a problem or share an idea.

## How a run goes

Start with `/adlc-next <request>`. Signals choose the needed steps:

1. Plan the change, ask questions, and get person approval when needed.
2. Write failing tests, then build the change. The core freezes the tests and runs the checks itself.
3. Run static checks, mutation tests and review as required. Fix confirmed findings.
4. Sign the certificate, push the refs and run branch, then open a pull request. A person decides whether to merge.

A change with no signals takes the minimal path. See [the step contract](docs/contract.md#6-steps) for the full order.
The [pull-request tail](docs/decisions/015-pull-request-step.md) checks the open pull request after certification;
personal `pullRequest.hold` stops before that tail, leaving the pull request to you.

Use `/adlc-next-settings` (or `/adlc-next settings`) to pick personal settings in OpenCode.
`adlc-next settings` lists choices and their sources; `adlc-next settings set pullRequest.hold true` changes one.
Available keys are `pullRequest.hold`, `worktree.mode` and `owner.away`. The core reads the worktree choice; its behaviour is pending #325.

Eval policies are not settings. A harness sets `ADLC_NEXT_EVAL` before starting the core, pointing to
an external `adlc.eval/1` config. Its `questions` section can use
`{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable.","otherwise":"stop"}`.
The model-backed owner is packet-only, not a repository model role. See [eval mode](docs/contract.md#75-eval-mode)
for the full config, fallback rules, intervention counts and marked evidence.

`adlc-next settings set owner.away 10m` takes an unanswered planning question's recommended answer after ten minutes.
Choices are `off` (the default), `5m`, `10m`, `30m` and `1h`. The personal file stores `{"owner":{"away":"10m"}}`.
The core checks the deadline on the next run request; an adapter with end-of-turn support also wakes the waiting chat.
Only a person in a terminal can turn away on. An agent may only turn it off.
The wait starts when the question was first asked, even if you turn away on later.
Status, the dashboard and the approval request show away answers and their times. Before plan approval, submit a late
`answer <id> <text>` to replace one. Plan approval, handovers and stop always wait for you.
See [settings and policy](docs/contract.md#12-settings-and-policy) for defaults and advisory locks.

The [gate's status comments](crates/adlc-gate/src/comment.rs) reuse marked bot comments when the author is hidden.
They try newest first within each group (GitHub Actions, then other bots), skip only 403/404 edit errors, and create
a comment only when none can be edited.

## In this repository

- [`crates/`](crates): the core, checks, evidence, models, review and supporting libraries.
- [`adapters/opencode/`](adapters/opencode): the OpenCode plugin; it forwards calls to the core.
- [`packs/`](packs): built-in language and review rules.
- [`conformance/`](conformance): rule vectors and test repositories.
- [`release/`](release): distribution tooling.

[Getting started](docs/getting-started.md) · [Contract](docs/contract.md) · [Decisions](docs/decisions/README.md) ·
[Agent rules](AGENTS.md) · [Notice](NOTICE.md)
