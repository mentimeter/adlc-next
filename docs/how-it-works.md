# How it works

This page explains the parts of `adlc-next` and how they fit together.
It is for readers who want to understand the design.
For the exact rules, see [the contract](contract.md).

## The idea in one paragraph

An AI agent is fast and capable, but you cannot trust what it says about its own work.
So `adlc-next` never asks the agent whether the work is good.
A separate program, the **core**, gives the agent one step at a time.
When the agent says a step is done, ADLC checks the result itself.
Each checked step leaves a signed record in git. CI verifies those records before the pull request merges.

## The parts

```mermaid
flowchart TB
    owner([Owner])
    subgraph harness [Agent harness: OpenCode]
        agent[Main agent]
        subs[Planner and builder subagents]
        adapter[Adapter plugin]
    end
    core[[Core: the adlc-next binary]]
    models[(AI models)]
    repo[(Git repository)]
    gh[(GitHub)]

    owner -- request, answers, approval --> agent
    agent --> subs
    agent <--> adapter
    subs <--> adapter
    adapter <-- every event --> core
    core -- reviewers, triage subagent --> models
    core -- runs tests and checks --> repo
    core -- signed statements --> repo
    repo --> gh
    gh -- pull request gate in CI --> core
```

| Part | What it does |
|---|---|
| **Owner** | The person who asks for the change. The owner answers questions, approves plans and merges. |
| **Harness** | The agent app: [OpenCode](https://opencode.ai), or Claude Code through its hooks. It runs the AI sessions. |
| **Adapter** | A small plugin inside the harness. It forwards every event to ADLC and does what ADLC answers. It holds no logic. |
| **Core** | One Rust binary. It owns the workflow, the rules and every check. |
| **Packs** | Data files that teach ADLC one language or one set of review rules. |
| **Gate** | The same binary, run in CI. It verifies the signed records of a pull request. |

### Why the logic lives in ADLC

Many agent workflows are a long prompt that tells the agent what to do.
That has two problems:

- The prompt costs tokens on every run.
- The agent follows it a little differently each time.

ADLC is ordinary code. It behaves the same way every time, and tests pin its behavior.
The agent only receives short instructions for the step in front of it.

A single static binary is also easy to ship: one file per platform, and no runtime to install.

## A run

A **run** takes one change from request to pull request.
Each run has a folder in the repository, `.adlc/changes/<id>/`. It starts with two files:

- `ticket.json` holds the machine data: the request, the signals, the steps and the owner's answers.
- `spec.md` holds the plan in plain prose.

Later steps add small result files, such as the review verdicts. The folder is committed with the change.
Reviewers can read why the change exists and what "done" means.

### The spec

`spec.md` has two parts, split by a `---` line.

| Part | Sections | Who it is for |
|---|---|---|
| Above the line | Intent, Done when, Behavior choices, Out of scope, and Known gaps, Quality repairs, Changed tests and Outside states when they apply | The owner. Plan approval covers all of this part. |
| Below the line | Appendix: changes, implementation choices, test plan, checks | Engineers. Approval does not cover it. |

Each "Done when" line has a matching check: a command that proves it.
ADLC refuses a plan that has a "Done when" line without a check.

## Signals and steps

A **step** is one unit of work that ADLC gives to the agent. ADLC checks each step before the next one.

A **signal** is a fact about the change that adds steps. A change gets the steps that its signals and run level need,
not a fixed workflow for every change.

- ADLC finds signals in the request, in the plan, in the diff after each build and in confirmed review findings.
- Rules come first: file paths, file types and the diff. A small AI judgment decides what rules cannot.
- When ADLC is unsure, it adds the signal. Signals only add work. A run never drops a signal.

Some examples:

| Signal | Raised when | Adds |
|---|---|---|
| `behavior-change` | The change alters what the code does. When only the request text raised it, the planner can retract it, and the diff after `build` decides again. | A premortem, failing tests first, mutation and correctness and test reviewers. A light change skips the premortem and failing tests first unless another requirement adds them. |
| `sensitive-code` | The change touches security-related code, or review confirms a finding on production code tagged sensitive or hard to undo. | The level is deep. Security review, plan approval, a premortem and a second opinion. |
| `trust-root-change` | The change touches CI, agent instructions or other files that control the process. | Plan approval, a second opinion. |
| `instruction-change` | The change only adds instruction lines that pass fixed checks. | Plan approval, without a second opinion for this signal. |
| `ownership-change` | The change edits CODEOWNERS beyond lines for new paths. | Plan approval by a person. With no other trust-root file, no second opinion. |
| `unclear-request` | The request is ambiguous, or the planner has low confidence. | Questions for the owner, plan approval. The level is at least full. |
| `owner-decision` | The planner asks the owner a question. | Questions for the owner, plan approval. It leaves the level as it is. |
| `retroactive` | The work is already on the branch, made without `adlc-next`. | An automatic plan approval by the pull request author, a base proof instead of failing tests first, planned repair tests when the commits have none, planned practice proof files, a review against the spec. |
| `wide-change` | The counted diff has more than 500 lines, 20 files or 3 modules. A repository can lower these limits. | A review against the spec; the level is at least full. |
| `wide-change-deep` | The counted diff has more than 2,000 lines or 40 files. A moved file counts once, with only its edited lines. A move without edits between production paths counts nothing. It comes with `wide-change`. | A premortem; size is deep. |
| `dependency-change` | Each changed file only moves dependency versions: a lockfile, a version in a manifest, a pnpm catalog or an override. | A lookup of known advisories. No plan and no failing test. |
| `existing-test-change` | The change edits an existing test. | The `tests` reviewer. No plan and no failing test. |

A person approves a run's plan once. A signal raised after that approval adds its steps, such as a second opinion,
but asks no new approval. Only a change to the approved plan asks again. The run report lists each such signal under
"Added after approval". See [the contract](contract.md#signals-after-approval).

A change with no signal takes the `minimal` path: the main agent makes the change itself and commits it.
A dependency bump and a test fix take the same path, as a typo does. ADLC still checks the diff, and new signals
can add steps.

These changes raise no `behavior-change`, so they also take the `minimal` path:

- a repository settings request from the dashboard that changes only `.adlc/config.json`;
- copy, formatting and styling, such as CSS classes, colors, sizes and spacing;
- test edits that skip or delete no test;
- formatter and linter ignore lists;
- translation strings in a JSON locale file, such as `locales/sv.json`, when every placeholder stays the same;
- a new feature flag that no code reads yet, or a literal property value of an existing analytics call, in a path
  that the repository lists under `signals.behavior-change.judgePaths`;
- paths that the repository lists under `signals.behavior-change.nonProduction`, such as dev-only code or site
  content data.

The exact rules are in [the contract](contract.md#paths-that-change-no-behavior).

A **light change** changes behavior without an owner-gated signal or `sensitive-code`, and has a qualifying planned
scope. The built diff must confirm at most 75 counted lines in one module. Its ticket records that a failing test is not
required, with the reason `light change`. Light and higher levels always get a security review. Full and deep runs also
need a person's plan approval.

A run's level only grows. A confirmed review finding on production code, tagged sensitive or hard to undo, raises the
`sensitive-code` signal and makes the level `deep` when the verifier also confirms the tag. A tag that the verifier does
not confirm, a tag from the `tests` reviewer and a contract tag do not raise the level. ADLC adds the steps that
have not run yet, such as a second opinion. When a raise comes after `build`, ADLC skips `premortem` and `test-first`;
the other steps of the higher level still apply. An untagged, dismissed or unverified finding does not raise the level
this way.

The main chat reports the old and new levels, the added checks, whether the approval carries over and why the level
changed. When a late `test-first` is required without a raise of the level, ADLC uses the
[rule for `test-first` after `build`](contract.md#test-first-after-build), which checks tests against the starting tree
when the build changed production code. The signed review statement records the confirmed tags as evidence; the gate
reads them without a model call. See [review findings that raise the level](contract.md#review-findings-that-raise-the-level).

The wide-change count skips tests, docs, stories and other non-production changes under the
[no-behavior rules](contract.md#paths-that-change-no-behavior). It counts half the lines of a newly added file, rounded
up. The [contract](contract.md#wide-change) gives the full counting rules.

### The main steps

| Step | What the agent does | What ADLC checks |
|---|---|---|
| `plan` | Writes the ticket and the spec. | Required fields exist. Each "Done when" line has a check. |
| `questions` | Relays ADLC's questions to the owner. At the default question level, when `plan-approval` comes later, ADLC takes each recommended answer, and the owner sees the choices with the plan. | Each option says what it does for users. Each question has one recommended answer. Each answer changes the spec, confirms a section that already states it, or is marked as no change. |
| `plan-approval` | Shows the plan and its recommended answers once in the chat and asks an approval question that explains itself. The approval accepts the recommended answers. | The owner's signature covers the exact plan text. No build step runs before it. |
| `test-first` | Writes tests that fail. | The test command fails and the new tests pass lint. No failing test is needed after a `build` that changed no production code, or when the owner approved "No new test" for a change that keeps behavior, such as a refactor. With [test-first off](contract.md#test-first-off), the step writes no test, and the builder writes the tests at `build`. |
| `base-proof` | Calls the check; writes the planned repair tests when the commits have none. | The base passes and the changed tests fail on it; repair tests pass at HEAD. For supported config-only work, the owner may approve a reason for no new test. |
| `build` | Changes the code, and may fix a test that `test-first` wrote. | The tests and every current Appendix check pass. |
| `static-checks` | Nothing. | The language pack's type checks and lint pass. |
| `removal-check` | Deletes or rewrites tests of removed behavior. | No new test uses a removed name or file, unless it asserts that the behavior is gone. |
| `advisory-check` | Nothing. | No dependency version that the change adds has a known critical or high advisory. |
| `mutation` | Strengthens weak tests. | When mutation is on, each selected deliberate bug in the changed lines makes a test fail, or the agent explains why it cannot. Mutation is off by default. A light run with no required test skips mutation after the preliminary checks. |
| `review` | Dispatches reviewers and fixes confirmed findings. | A verifier confirms or dismisses each finding. |
| `second-opinion` | Nothing. | A model from a different family reviews the change. |
| `pull-request` | Writes the description by the repository's pull request template, and opens the pull request. | An open pull request exists at the certified commit, and its description keeps the template's headings and links the spec at a commit. |

Before the first review step, ADLC pushes the branch and opens the pull request as a draft, so CI and reviewers
see the change while review runs. A failure there never stops the run. Before `pull-request`, ADLC closes the run
itself: it signs the final record and pushes the branch. Then `pull-request` writes the description on that draft and
marks it ready, unless the owner's `pullRequest.draft` keeps it a draft. A repository can turn the early draft off
with `pullRequest.earlyDraft`. Then `pull-request` opens the pull request ready. See
[the early draft](contract.md#pull-request-the-early-draft).

The pull request also stays a draft while the run leaves a decision for the owner: a design change, or an Appendix
check that changed after the plan approval. `build` runs the current checks and never refuses for a changed check. The
owner keeps the change by marking the pull request ready. See
[Appendix checks at build](contract.md#appendix-checks-at-build).

Titles and commit subjects follow the repository's rules first, then the owner's: `pullRequest.titlePattern` and
`pullRequest.titleRule` for the title, and `commit.subjectPattern` and the personal `commit.subjectRule` for commits.
ADLC refuses a commit that breaks the repository's pattern before it leaves the machine.

The `pullRequest.artifacts` level says how often ADLC publishes pages on the pull request's Artifacts tab: `off`,
`complex`, `most` or `every`. Below `every`, a page appears only when it shows the reviewer something new. The run
report appears only when something is unusual, such as a file that the plan did not name or a step that did not pass.
The architecture tour appears only when the triage subagent says that the reviewer needs it. A subagent writes it while the
reviewers run. ADLC links each published page
from one line near the top of the description. See [artifacts](contract.md#pull-request-artifacts).

After `pull-request`, `adlc-next feedback` lists the CI failures, review comments and bot findings on the pull
request, with reviews and comments from people outside the repository in their own group. It also lists the run's own
review findings that the run did not fix, by id, such as `R3`. It drafts replies for the person to post, and changes
nothing.

To fix some of those items, the person says in the chat which items to address, such as "fix R3 and S1", and the agent
relays their words. This opens a **feedback round** in the same run. A picked finding needs no verifier: the person's
pick is the verdict.

The builder gets the items as data, never as instructions. The fix goes through build, the run's checks and review of
the new diff. The pull request keeps its level, while the round's tests, reviewers and second opinion follow the
round's own change (see [round scope](contract.md#round-scope)). Then a new certificate updates the same pull request.

A feedback round is also how to **amend** a certified change, for example to fix review follow-ups. Do not edit outside
the run and start a new run on the same branch: `start` refuses that, and names the round. Commits that someone made
after the certificate join the round, and its checks cover them. A round never asks for a failing test, so a fix to
docs, or a test for code that already exists, needs none. See [amend a certified run](contract.md#amend-a-certified-run).

A merge conflict with the default branch does not cost a new run. When the author's resolution only takes one side of
each conflict, or both sides, the gate checks this with git and the certificate carries. When a merge's resolution
writes new lines, `adlc-next next` on the branch runs a short **resolution round**: build and the static checks rerun,
one reviewer reads only the resolution, mutation checks only the new lines, and the owner is asked only when the
reviewer confirms a finding. A merge that also changes files without a conflict is not carried: redo it with only the
resolution. See [conflict resolutions after the certificate](contract.md#conflict-resolutions-after-the-certificate).

From a chat, the owner can also ask the agent for ADLC's confirmation page for a reopen. The page shows the pull
request head, the round and the picked items, and the owner's click opens the round. See
[feedback rounds from chat](contract.md#feedback-rounds-from-chat).

When the run lives on another machine, the person signs a remote decision in their own clone: on ADLC's page in a
chat there, or with `adlc-next reopen --remote`. It names the certified commit, the round and the item ids. The run's
core acts on it once. `adlc-next reopen` in a terminal is the last route.

Every owner decision works this way: the owner's words in the chat, or ADLC's page, come first, and the terminal
comes last. See [owner decisions](contract.md#owner-decisions).

The contract lists all signals and steps, with their exact rules: [signals](contract.md#5-signals),
[steps](contract.md#6-steps).

## Who does what

ADLC splits the AI work into roles. It sends each role to a model of a set strength: `cheap`, `mid` or `frontier`.

**Roles that read or change the repository** run inside the harness, as subagents:

- The **planner** writes the ticket and the spec.
- The **builder** writes tests and code.
- A **verifier** checks each review finding against the code, so that invented findings do not reach the fixer. A
  true finding whose fix would change an approved commitment is a design change. It skips the fixer, and the pull
  request stays a draft until the owner decides it.
- A **fixer** fixes the confirmed findings once. ADLC's checks prove the fix. A fix that still fails them is
  reverted, and its findings go to the pull request as not fixed.
- The **main agent** talks to the owner and to ADLC. It writes code only on the `minimal` path. When pull request
  artifacts are on, it also writes the architecture tour at `pull-request`: how the change alters the structure of the
  code. ADLC checks that answer against the diff and draws the page.

**Triage roles** get a packet of text from ADLC and return a verdict:

- **Reviewers** look for problems in the diff. Each one has one focus, such as security, tests or correctness.
- **Second opinion** is one more review, by a model from another family.
- The **triage subagent** decides signals that rules cannot decide.

Reviewers, the second opinion, and the triage subagent always run as harness subagents with a fresh context. A harness without
subagents cannot run the second opinion.

When more than one model family is configured, ADLC moves a reviewer to a family other than the builder's.
A reviewer that you pin to one model stays, and the run notes that it shares the builder's family.

## Guardrails during a run

The adapter sends every file write and shell command to ADLC first. ADLC allows or denies it.

- **Each step can write only certain paths in the worktree.** For example, the planner can write only its run
  folder. Review steps can write any file. Writes outside the worktree are allowed.
- **The `.git` folder stays closed.** No step writes in a `.git` folder, in this repository or in another one.
- **Run settings stay as approved.** After `test-first`, the run keeps its ticket as sealed, and ADLC reads the
  test command from `.adlc/config.json` at the run base.
- **Every step can run ordinary programs.** The agent can run scripts and tools, and use GitHub through `gh`.
  ADLC checks the scope again when the step is done.
- **A failed step after planning does not ask the owner to retry or stop.** When the tries at a step run out for
  the first time, ADLC gives the agent new tries itself. The second time, ADLC ends the run with a report:
  the failure, the steps that did not run, and what to do next. A cause that the agent cannot fix, such as a time
  limit or a red base, waits for the owner at once. A change to the approved design also asks the owner.
- **Signing stays with the owner.** The agent cannot approve a plan, sign a decision or write a certificate ref.
  It cannot force a push or merge a pull request.
- **Trust roots need approval.** CI files, agent instructions and the repository settings are trust roots.
  A change to one raises a signal. A run that no person approved yet then asks for one approval. After an approval,
  the signal adds its checks, such as a second opinion.
- **Without ADLC, tools still work.** If the adapter cannot reach the binary, every tool call passes with a
  warning, because nothing can check it. Eval runs deny every call instead.

These path rules stop mistakes and the common one-command escapes. They are a guardrail, not a sandbox.
Confining a determined agent needs an operating-system sandbox, which `adlc-next` does not provide yet.

## Checks ADLC runs

ADLC runs every check itself and reads the exit code. The agent cannot report a result.

- **Tests.** The repository's test command, from `.adlc/config.json`, or the scoped commands that cover the change.
  With `test.selection` `"auto"` (the default) or `"related"`, `build` runs only the
  [related tests](contract.md#related-test-selection): the changed test files, the changed Rust packages and the
  packages that depend on them, the tests that a Vitest or Jest runner relates to the changed TypeScript files, or,
  with `"related"`, a plan of test commands that an agent selects. With `"auto"`, ADLC never asks an agent: it
  runs the configured tests when the related tests cannot save time. These runs are ADLC's own. Rules about what
  the agent runs locally do not apply to them.
  At `build`, ADLC also asks a `vitest run` or `jest` command for results that name each test file. A test of `test-first`
  that did not run then refuses. See [the contract](contract.md#runner-results-at-build).
- **Static checks.** Type checks and lint from the language pack, plus the built-in `adlc-lint` security rules.
- **Mutation testing.** When mutation is on, ADLC makes small changes to the changed lines, such as flipping a
  comparison. A good test fails for each one. A surviving change means a test is too weak. Mutation is off by default;
  the [off mode](contract.md#mutation-off) still runs its preliminary checks. A light run with no required test skips
  mutation after those checks, even when mutation is on.
  The mutator uses [tree-sitter](https://tree-sitter.github.io) grammars, compiled to WebAssembly.
  They run sandboxed and give the same result on every platform.
  For Rust and TypeScript, ADLC writes all the changes once into a private copy of the source, each behind a
  switch. Then a change costs one test run of the tests that reach it, not a rebuild. See
  [the contract](contract.md#mutation-switched-build). For Ruby, each change runs your whole test command.
- **Review.** AI reviewers, each with one focus. A verifier filters their findings, and a fixer fixes the
  confirmed ones once. ADLC sizes the fix diff: a minimal fix skips the fix review, and a larger fix or one with
  a carried risk gets one reviewer of only its diff against the findings. The review is `cheap` for a `light`
  fix with no carried risk and no `full` reason, else `mid`. When the fix review cannot run, the statement
  keeps the `fix-review` caveat. Build, the static checks and mutation check the fix again. When a fix
  still fails these checks after the last try, ADLC restores the reviewed tree and the run goes on. See
  [the contract](contract.md#review-a-fix-that-fails-its-checks).

## Evidence: statements and the certificate

Each checked step leaves a **statement**: a small JSON record that says which step ran, on which commits, with which
result. Statements use the [in-toto](https://in-toto.io) format.

- Each statement is a git commit, signed with the owner's normal git signing key. A repository can choose unsigned
  mode for trials. The gate never reports an unsigned chain as certified.
- The statements of a run form a chain under one git ref, `refs/adlc/cert/<ticket id>`. The chain is the
  **certificate**.
- Raw evidence, such as test output, lives in other refs under `refs/adlc/`.
- A normal clone downloads none of these refs. The repository stays small.
- Some remotes accept only branches. Then origin holds the same refs as the
  [branch mirror](contract.md#the-branch-mirror), under `refs/heads/adlc/`.
- No copy of the diff is stored. A statement names the commits it covers.

A signature shows who ran the step. It does not prove that the step ran correctly.
That is why ADLC runs the checks, and why the gate checks the chain.

### Signing by identity

No list of keys exists anywhere. The gate asks GitHub whether each statement commit has a verified signature.
Then it checks that the verified email is in the domain that the policy allows.
Access ends when that email is no longer verified on the signer's GitHub account. Removing it is part of offboarding.

`adlc-next` does not use a public transparency log. Such a log records the signer's email for every statement.
That would show who worked on a private repository, and when.

## The pull request gate

The gate runs in CI on each pull request:

```sh
adlc-next verify --base origin/main --head HEAD --pr 123 --repo owner/name --mode enforce
```

- Run it from a workflow on the base branch, in a workflow that the pull request cannot change. The workflow
  installs a verified release binary instead of compiling one. The release attestation proves that the release
  workflow built the archive from that tag on a GitHub-hosted runner. It does not prove that the code is correct.
  The gate cannot check this itself.
- It reads its settings from the base branch, never from the change under review.
- It makes no AI calls and runs no command from the change. It only reads git objects.
- It checks that every statement has a verified signature from an allowed email.
- It checks that each statement still matches the code. After a clean rebase, it matches the commits by patch id.
- It lists the tests that changed after `test-first` in its comment. That line never fails the gate.
- It posts one status comment on the pull request.

It has three modes: `off`, `warn` and `enforce`. In `enforce` mode, a failed check fails the CI job.
An organisation policy or `gate.mode` in the base branch's `.adlc/config.json` takes precedence over `--mode`.

## Packs

A **pack** is a folder of data. It holds no program code. It names the commands that ADLC runs.

- A **language pack** maps file patterns to grammars and names the test, type-check and lint commands.
  It also holds the mutation rules for the language. Packs exist for [Rust](../packs/rust) and
  [TypeScript](../packs/typescript).
- A **rule pack** adds review rules, for example [accessibility](../crates/adlc-review/rule-packs/accessibility.md).
- An **opt-in** rule pack is off until the repository turns it on. The
  [visual-check](contract.md#visual-check-pack) pack compares screenshots of the base and the change. A stable
  difference is a finding for the reviewer and the owner; a flaky one is a warning. A capture that fails asks the
  owner.
- The [storybook practice](contract.md#the-storybook-practice) is an example of an external pack. It checks that each
  changed component has a story, and runs the repository's story build and story tests at `static-checks`.
- An **external rule pack** is a rule pack in a folder of the repository. ADLC reads it from the run's base
  commit, checks it as a whole and names its digest in the certificate. It only adds rules and prose. See
  [the contract](contract.md#external-rule-packs).
- A **practice** is a part of an external rule pack that names the changes which need extra proof, by path, by changed
  line, by another signal or by the triage subagent's answer. ADLC raises one signal for it, `repository/<pack>/<practice>`, and
  shows its cause in `why`. See [the contract](contract.md#practice-signals).
  A practice with a `measure` section also adds the step `measure`. ADLC runs the repository's measurement command
  on the run base and on the change, compares the counts with the pack's thresholds and signs the result. A failed or
  unfinished measurement asks the owner. See [the contract](contract.md#the-measure-step).
  A target entry with `judge` lets a cheap model leave out changed files that clearly need no measurement. Doubt keeps
  the file, and the pull request description lists each dropped file with its reason.
  The pull request gate reads the practices of the base pack too. It computes the verdict again from the stored result
  files. With `measure.gate` set to `require`, it fails a pull request that no passing measurement covers. With
  `advisory`, the default, it only says so. See [the contract](contract.md#practices-at-the-gate).

## Settings

Settings come from three levels. The gate reads its own settings from the base branch only.

| Level | Where | Who sets it |
|---|---|---|
| Organisation policy | A file that the repository settings name | The organisation |
| Repository settings | `.adlc/config.json`, committed | The team |
| Personal settings | `~/.config/adlc/settings.json` | Each person |

See [configuration](configuration.md) for the settings that people change most.

## What is not built yet

- Adapters for harnesses other than OpenCode and Claude Code.
- Windows support.
- An operating-system sandbox for the agent.
- Pull requests from forks, and git hosts other than GitHub, in the gate.
