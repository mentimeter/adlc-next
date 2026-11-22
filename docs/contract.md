# adlc-next: the contract (draft 1)

Draft of 2026-11-12. Nothing here is built. This file states the formats and commands that code and tests are written
against. It comes from a set of design decisions and six short experiments ("spikes") that tested their assumptions.

The spikes it cites: 1, a machine-checked proof of the path matcher; 2, a generic mutation tester; 3, evidence in git
refs; 4, a thin adapter for OpenCode; 5, builds for macOS, Linux and Windows; 6, the core-driven loop on real tasks.

How to read it:

- **Decided** marks what a decision or a spike already settled.
- **Proposed** marks a choice that is not settled yet.
- **To verify** marks something that still depends on a test.

## 1. Words

An **eval run** uses a process-owned simulated owner, not a person's approval (§7.5).
Its evidence is always marked and never certifies a real change.

| Word | Meaning |
|---|---|
| Core | The `adlc-next` binary. It owns the workflow, the rules and every check. |
| Adapter | The small files that connect one agent harness to the core: a shim and the command text. |
| Run | One change, from request to reviewed pull request. A run has one ticket and one spec. |
| Existing work (**Proposed #324**) | Committed branch work that no run has checked. Its run starts with or without a request and proves tests against the merge-base, not their order of writing. |
| Step | One unit of work that the core hands to the agent. The core checks it before the next step. |
| Signal | A fact about a change that adds steps to its run (for example, it touches sensitive code). |
| Statement | A small signed record that one step ran on one change, with its result. |
| Certificate | The chain of statements for a run. The pull request gate verifies it. |
| Pack | A folder of data that teaches the core one language (language pack) or one set of rules (rule pack). |
| Policy | An organisation's settings. It can set a value and lock it. |

## 2. What lives where

| Thing | Place | In the commit? |
|---|---|---|
| Ticket and spec of a run | `.adlc/changes/<id>/ticket.json` and `spec.md`, one folder per change (**decided**) | Yes |
| Repository settings | `.adlc/config.json` | Yes, optional |
| Team rules | `REVIEW.md` in any directory; checks in `.adlc/config.json` | Yes |
| Adapter | User-level plugin by default; a repository copy is optional (**decided**, spike 4) | Optional |
| Statements and raw evidence | Git refs under `refs/adlc/` | No |
| State of a run in progress | `<git dir>/adlc-next/`, copied to a ref on push | No |
| Personal settings | `~/.config/adlc/settings.json` (**decided**) | No |
| Organisation policy | A file the organisation publishes; see [section 12](#12-settings-and-policy) | No |

A change with no signal adds nothing to the commit.

## 3. The ticket

The ticket holds the machine data of a run, so that the spec stays clean prose (**decided**). JSON, validated against a
published JSON Schema.

```json
{
  "schema": "adlc.ticket/1",
  "id": "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH",
  "title": "Keep line breaks in small text",
  "request": { "text": "…", "source": { "kind": "issue", "ref": "…" } },
  "scope": ["src/slides/**"],
  "signals": [
    { "id": "behavior-change", "from": "request", "reason": "changes how text is rendered" },
    { "id": "ui-change", "from": "diff", "reason": "src/slides/Text.tsx" }
  ],
  "steps": ["plan", "design-loop", "test-first", "build", "static-checks", "mutation", "review", "certificate"],
  "size": "standard",
  "decisions": [
    { "id": "D1", "question": "…", "answer": "…", "by": "owner", "specSection": "Done when" }
  ],
  "tests": { "required": true, "skipReason": null },
  "links": { "issue": "…", "stack": { "parent": null } }
}
```

- `id` is `T-` plus a ULID, as today.
- `signals` records each signal with where it came from and why (**decided**: every run keeps this for later study).
  `from` is `request`, `diff`, `repo-config`, `ci` or `chain`.
  **Proposed (#324).** `branch` records the core's `existing-work` signal.
- `steps` is what the signals switched on. `size` is an internal summary (`small`, `standard`, `deep`) for metrics; people
  are shown the steps and the reasons, not the size (**decided**).
- `decisions` holds each owner question with the answer word for word, and the spec section it changed, or `null` with
  `"noChange": true`. Planning cannot finish while an answer has neither (**decided**).
  **Proposed (#501).** When the owner picks a planner option by its number, the answer is that option's text, byte for
  byte, and the run state keeps the owner's words as the answer's `reply` (§7.2).
  `by` is `owner`, `away` or `eval`; `away` records a recommendation taken under personal `owner.away` (§7.2),
  and `eval` records a process-owned simulated answer (§7.5).
- `tests.skipReason` is filled when no failing test is required (styling, copy, config, a dependency bump, generated
  files) (**decided**).
- Approvals, results and timings are not in the ticket. They are statements ([section 9](#9-statements-and-the-certificate)).

**Proposed (#362).** In a new-work ticket, the core records the first issue named in the request as
`request.source: {"kind":"issue","ref":"<owner>/<repo>#<N>"}`. If the repository is unknown, the ref is `#<N>`.
The core sets `links.issue` to the issue URL when the repository is known. Both fields are kept even if the read fails.
A plain request still uses `kind: "text"`. Existing-work runs also read named issues, but keep `kind: "existing-work"`.

**Proposed (#324).** A run for existing work uses `request.source.kind: "existing-work"`. With `start <request>`,
the core preserves the person's request and selects intent source `request`, without an intent question. Otherwise
the core writes: "Check the `<N>` commits on this branch that no run has checked." `D1` is reserved for the intent
answer in these runs, with `specSection: "Intent"`; planner questions start at `D2`.

The optional, core-owned `existingWork` object in `adlc.ticket/1` holds:

- `base`, `baseRef` (`refs/remotes/origin/HEAD`), `head` and `patchId`: the single merge-base `B`, its ref, HEAD at
  start `H`, and the stable patch id of `B..H`. Object ids are lowercase hexadecimal, 40 or 64 characters.
- `commitCount` and `commits`: the full count and up to 50 `{sha, subject}` entries, oldest first. Subjects are
  scrubbed, stripped of control characters and cut at 120 characters.
- `owner`: `kind`, `head` and `readAt`, plus the read described in §7.2. `pr-approvers` has `pullRequest`
  (`number`, `url`, `headSha`, `draft`), `approvers`, `staleApprovers` and `changesRequested`. Each review entry is
  `{login, reviewId, commit}`. Each list holds at most 20 entries and has a full count: `approverCount`,
  `staleApproverCount` or `changesRequestedCount`. `runner` has `reason`, no `approvers`, and may retain the pull
  request and other review lists. No runner name is stored; the statements name their signer.
- `intent`: `{source: "pull-request"}`, `{source: "commits"}`, `{source: "answer", decision: "D1"}` or
  `{source: "request"}`.

Commit counts and review ids are positive integers; review-list counts may be zero. Logins have at most 39
characters, `readAt` at most 40 and the pull request URL at most 2,048. The published ticket schema defines the shape.
The planner cannot add, change or remove `existingWork`; the core restores its own value before checking the draft.
The [ticket scenarios](../crates/adlc-ticket/tests/existing_work.rs) pin its shape and approval binding.

The **whole** `.adlc/changes/{run}/ticket.json` is sealed, including before `test-first` or `base-proof` (**Proposed #324**). Every non-planning step check
requires its bytes to match the last core seal. An edit to scope, title, request, decisions or run fields after approval
is refused with the next action to restore the ticket; `test-first` cannot adopt that edit as its initial freeze.

Planner writing is allowed only in `plan`, `questions`, and a `plan-approval` change dispatched by the core after the
owner supplied the requested change. The core re-seals those drafts. A new approval request or a person's approval
closes that change-writing permission. Invalid drafts get normal schema or planning feedback, not a request to
restart the run. No other step may change the ticket directly.

After `test-first` or `base-proof` (**Proposed #324**) accepts the run, the ticket is also in the whole-file freeze with the tests and repository config.
Skip preparation freezes it too, including a run that goes to `build` without `test-first`. After that boundary,
neither the core nor a planner may rewrite the ticket. Later requirements live in run signals and statements.

During planning, the core records a ticket digest after each accepted draft and each of its own writes, including
owner-answer recording and run-field updates. A core write verifies the previous seal against the bytes it reads,
before it writes; a mismatch leaves the ticket unchanged. This also applies after accepting an authorized
planner draft. It seals the whole result and never blesses an intervening edit outside that writing phase. Run-field
updates occur only in `plan`, `questions`, and the initial `plan-approval`, before any checked step.

## 4. The spec

Markdown prose with no ids in it (**decided**). A spec has two parts, split by a `---` line (**decided**, #293):

- **Above the line:** what the change does, for anyone who uses it. A product manager or a designer reads this part,
  approves it and trusts the rest. Plain words; no paths, code or commands, except test paths in `Changed tests`
  (**Proposed #420**) and `Outside states` (**Proposed #479**).
- **Below the line:** the Appendix, for engineers: how the change is built and how it is checked.

| Heading | Content | Covered by the approval |
|---|---|---|
| `# <title>` | One line | No |
| `## Intent` | Why, and the outcome, in a few sentences | **Yes** |
| `## Done when` | Plain outcomes, one per item; an indented line continues the item above it | **Yes** |
| `## Behavior choices` | Optional. One line per choice someone who uses the change can see | **Yes** |
| `## Out of scope` | What someone might assume this change does, and it does not (may be empty) | **Yes** |
| `## Known gaps` (**Proposed #324**) | Required only for existing work. What intent asks for but the commits lack and nobody will build in this run; `None.` is valid | **Yes** |
| `## Changed tests` (**Proposed #420**) | Optional. One ``- `<test file>`: <why it changes>`` line per changed or removed existing test file | **Yes** |
| `## Outside states` (**Proposed #479**) | Optional. One line per state of an outside dependency that the changed code can reach | **Yes** |
| `---` | A line with only `---`, with a blank line above it | — |
| `## Appendix` | The parts below, in this order | No |
| `### Changes` | Optional. The files touched and the mechanism | No |
| `### Implementation choices` | Optional. One line per choice that only the code shows | No |
| `### Test plan` | Optional. The tests to write, the CI step that installs each outside tool, a skip when it is missing outside CI and a failure when it is missing in CI, and the edge values filters must reject | No |
| `### Checks` | Last. One `Check N: <command>` line for each done-when line | No |

At `plan`, `questions` and `plan-approval`, a check is refused when all its words, after leading `NAME=value` words,
are words of `test.command` or of a `test.scopes` command. Build already runs the test command, so such a check would
likely run the same tests again. The rule compares words only: it also refuses a check that drops a file or a package,
and it does not catch extra words such as `-- --nocapture`. A test config that cannot be read skips this rule; build
refuses that config.

**Proposed (#462).** At the same steps, a check that only proves something is absent is refused unless another check
in the spec is not absence-only. Such a check passes whether or not the behavior that stays still works, so the spec
needs an outcome for that behavior with a check that runs it. The rule reads words, after leading `NAME=value` words,
and knows these forms: `grep`, `egrep`, `fgrep`, `git grep`, `ag` or `ack` with `-L`, `-v` (also inside a
group of short flags such as `-rL`), `--files-without-match`, `--files-without-matches` or `--invert-match`; `rg`
with `--files-without-match`, `-v` (also grouped) or `--invert-match`; `test` or `[` with `!`; and `sh`, `bash`, `zsh` or `dash`
with `-c` and a script that is one of those, or a search or `test` after a leading `!` or before a final
`&& exit 1` or `&& false` (a trailing `;` and spaces are ignored). Other ways to prove absence, such as a repository script, are not recognized. The refusal names the check
and says: "Check N only proves that something is gone. Add a Done-when outcome for the behavior that stays, with a
check that runs it." The planner brief says the same.

**Proposed (#587).** Docs changes need no test. The planner brief says not to test the wording of docs text, so
a spec lists a docs change without a Done-when check of its wording. The `tests` reviewer flags a new test that only
checks docs or copy text.

A check runs without a shell. The core splits it into words with POSIX shell quoting rules. Single quotes keep
their contents literal. Double quotes keep their contents literal but refuse `$`, a backtick and `\`. Parts next to
each other join into one word. `""` is an empty word. Unquoted `[` and `]` pass as written; the core never expands
file names. Outside quotes, `|`, `&`, `;`, `<`, `>`, `(`, `)`, `$`, a backtick, `\`, `*`, `?` and `~` are refused.
A line break is refused anywhere, even inside quotes. An unclosed quote or a word starting with an unquoted `#` is
refused too. A leading `NAME=value` sets an environment variable only when `NAME=` is unquoted.
`plan`, `questions` and `plan-approval` refuse these checks, and so does `build`, before any command runs.

Only blank lines may sit between the `---` line and `## Appendix`. The core reads `Check N:` lines only under
`### Checks`. A heading or a `---` line inside a code fence is prose. Any other shape is refused, and the refusal names
the fix. A spec in the shape before #293, with `## Behavior` and no `---` line, is refused too.

In `## Done when`, a line that starts at the left edge starts an outcome, with or without a list marker. A line that
starts with a space or a tab belongs to the outcome above it, so a wrapped outcome, a nested list or an indented fence
is one outcome. Blank lines do not end an outcome. Outcomes are numbered in order, and outcome N needs exactly one
`Check N:`. A refusal quotes the whole outcome and names the line it starts on.

**Proposed (#524).** The text above `---` must be easy to scan. At `plan`, `questions` and `plan-approval`, the
core refuses it when:

- a sentence has more than 25 words;
- a paragraph has more than 50 words;
- a list item, with its indented continuation lines, has more than 40 words;
- a parenthetical lists three or more items, separated by commas or semicolons. Write them as a sub-list instead.

A word is a run of non-space characters, so a code span or a link counts as its words; a list marker is not a word. A sentence ends at `.`, `?`
or `!` before a space or the end of the text, except after `e.g.`, `i.e.` or `vs.`. Each heading, list item and
blank line also ends one. Code fences, tables and headings are not counted. In a run for existing work, quoted owner
text in `## Intent` (lines that start with `>`) is exempt. The refusal names the section and line, quotes the first
words, and names the fix: split the sentence, the paragraph or the list item, or move the items into a sub-list.
The rule runs only at those three steps, and not for a covered plan that a person's approval already covers; later steps, approval digests and the gate do not apply it, so existing approvals stay
valid. [The planning vectors](../conformance/vectors/planning/spec-readability.jsonl) pin each limit and the
exemption. The planner brief asks for an Intent shaped as an outcome sentence with the issue link, the reason as 2
to 4 bullets and one boundary line, and for Done-when outcomes whose first line reads alone.

**Proposed (#581).** At the same steps, under the same exemptions, the approved text also has length limits. Each
has a target and a refusal limit 10% above it:

| Part | Target | Refused above |
|---|---|---|
| `## Intent` | 100 words | 110 words |
| One Done-when outcome, with its continuation lines and sub-list | 60 words | 66 words |
| `## Done when` | 10 outcomes | 11 outcomes |
| All text above `---`, `## Outside states` included | 600 words | 660 words |

Words are counted as for #524. The limits are fixed: they do not depend on signals or on `size`, because the planner
can add signals and no diff exists at `plan`. The refusal names the section or outcome, the count and the limit, and
asks to aim for the target by cutting text or moving detail below `---`. The planning and readability vectors pin
each limit at and over it.

Sort a choice by what someone who uses the change can see, not by whether the work is product or platform work. A
**behavior choice** changes what a user, an API caller, another team or a CI job can see, or the owner answered it. An
**implementation choice** has one clear answer that only the code shows.

| | Behavior choice | Implementation choice |
|---|---|---|
| Product work | The link opens in the same tab. | Reuse the existing sanitizer. |
| Platform work | The gate fails when the spec has no title. | Read the file once and cache it. |

An approval covers the text of every section above the line plus the answers in the ticket's `decisions`
(**decided**, #293), including `Known gaps` for existing work (**Proposed #324**). An edit in the Appendix or the
title does not void it. An edit to a covered section does, and the next approval request shows only what changed.
The request ends by saying that the Appendix is not covered. A decision's
`specSection` names a section above the line, so the owner reads every answer in the part they approve. The checks are
not covered; #214 decides whether they freeze at approval.

**Proposed (#420).** The planner checks each requirement against the code and tests it touches. If they disagree,
ask a question and recommend keeping existing behavior unless the request explicitly changes it. If the plan changes
an existing test's expected behavior, list the test file and why under `## Changed tests`, above `---`. This section
requires plan approval, even if no other rule asks for it. Approval covers each named test file, not other test files.

**Proposed (#478).** The planner predicts these changes instead of leaving them for `build` to find. It reads the
existing tests next to the files the plan will change, and lists each existing test file it expects to change, with
a one-line reason: a renamed function, a removed client, a changed default. The planner brief says so. The gate
rule below is unchanged and is the safety net: a listed change needs no new question, and an unlisted one stops.

**Proposed (#479).** When `outside-dependency` is raised, the planner brief asks for the states the changed code can
reach and what it must do in each. Put `## Outside states` after `## Changed tests` if present, before `---`. Use
``- <dependency> — <state>: <behavior>. Test: `<test file>` ``
or `- <dependency> — <state>: <behavior>. Cannot happen: <reason>`. A hyphen can replace the dash between the
dependency and state. Omit the section when the changed code reaches no outside dependency, even if the signal
was raised. At plan, each `Test:` path must match a language pack's `testFiles` globs and use `/` separators.
A present section requires plan approval. Specs without it keep their approval digest.

**Proposed (#440).** The planner checks the code, tests and docs the request touches. It asks a question for each
concern: a conflict with them or with another requirement, a change to behavior other code relies on, an unsafe
request such as exposing private values, or work larger or riskier than the request suggests. The question names the
file and behavior in plain words and offers 2 or 3 concrete alternatives, such as keeping existing behavior, following
the request as written or making a smaller change. The planner recommends existing behavior unless the request
explicitly changes it, and never recommends following an unsafe request as written. Eval mode takes the recommended
option as usual.

**Proposed (#324).** For existing work, the planner writes an as-built spec from `B..H`. `Intent` comes from the
selected intent source (§7.2). `Done when` describes behavior the diff shows. With intent source `request`, the
planner may also add lines and runnable checks for extra work the person asks for, marked as not built yet.
After approval, `base-proof` takes the new tests for that work. The base-plus-tests run must fail. When any test
path changed after recorded head `H`, the selected command must also fail at HEAD before `build` makes it pass.
The planner never adds work nobody asked for.
These are planner instructions, checked by the person's approval and `spec-diff`, not a proof of what the diff means.

`## Known gaps` follows `## Out of scope`, before `---`. It names unmet intent that this run will leave unbuilt,
not more work to schedule. Never turn gaps into Done-when lines to close them. Explicitly requested work belongs in
`Done when`, not gaps. At planning it is required and must not be blank; `None.` is valid. It is refused in a normal
run. The gate refuses it without `existing-work` and requires it for intent source `request`; older existing-work
chains with other intent sources need not have it. Planning refusals say:

> The spec of a run for existing work needs a `## Known gaps` section after `## Out of scope`. Write what the intent asks for and the commits do not do, or `None.`

> `## Known gaps` is only for a run for existing work. Remove it, or move its lines to `## Out of scope`.

Both name the next action: "Update spec.md, then call done."

The approval also covers `base`, `head`, `patchId`, `commitCount`, the owner kind and reason, the pull request number,
sorted approver logins and the intent source.
Only a present `existingWork` adds this digest part; normal approval digests stay unchanged. The prompt adds base,
head, commit count, owner and intent source. Review ids, timestamps, review counts and subjects are not in that added digest.

**Known limit (#78):** the ticket's `tests.required` and `tests.skipReason` are not covered by that approval digest.
The core derives them from signals and seals the whole ticket. Mutation verifies that seal before reading
`tests.required`; verified run evidence may add a later test requirement, never waive the sealed one.
The pinning check is `mutation_requires_the_sealed_ticket_and_cannot_waive_its_tests` in
[`mutation_pack.rs`](../crates/adlc-packs/tests/mutation_pack.rs). Binding these fields to approval is deferred to #145.

## 5. Signals

**Proposed (#23).** Until the contract-change and ui-change signals exist, rules add reviewers to an
already scheduled review step. `contract` matches `**/migrations/**`, `**/migrate/**`, `**/openapi.*`, `**/swagger.*`,
`**/*.proto`, `**/*.graphql`, `**/*.graphqls` and `**/*.avsc`, plus repository contract paths. `accessibility` matches
`**/*.tsx`, plus repository UI paths. Built-in patterns ignore ASCII case; repository patterns keep case.
`spec-diff` runs above 20 changed files or 3 top-level modules, unless repository limits select it sooner. A module is
the first directory segment; root files share one module. Count distinct paths, including deletions and renamed-away
paths. Only run data exempted by the signal rules below is skipped; other files under `.adlc/changes/` count normally.
The vectors in `conformance/vectors/review/reviewers.jsonl` pin these rules.
The `reviewer_choice_vectors_pass` library test runs them. A binary conformance area can follow.

Identifiers of the starting list (**decided**):

| Id | Adds |
|---|---|
| `behavior-change` | `test-first`, `mutation`, reviewers `correctness` and `tests` |
| `ui-change` | `design-loop`, `visual-check`, the accessibility rule pack |
| `sensitive-code` | reviewer `security`, `premortem`, `plan-approval`, `second-opinion` |
| `contract-change` | reviewer `contract`, `consumer-list` |
| `hard-to-undo` | `premortem`, `plan-approval`, `second-opinion`, `rollback-note` |
| `wide-change` (**Proposed #588**) | `review` with reviewer `spec-diff`; `split-offer` and `premortem` join once they are built |
| `removal` | `removal-check` |
| `trust-root-change` | `second-opinion`, `plan-approval` |
| `unclear-request` | `questions`, `plan-approval` |
| `dependency-change` (**Proposed #585**) | `plan` and `build`; no `test-first`. `advisory-check` joins once it is built (#183) |
| `outside-write` | `consent`, where the consent guard is on |
| `existing-work` (**Proposed #324**) | `plan-approval`, `base-proof`, `review` with `spec-diff`; drops `test-first` |
| `existing-test-change` (**Proposed #420**) | `plan-approval`, `review` with reviewer `tests` |
| `outside-dependency` (**Proposed #479**) | Reviewer `tests` when review runs; no steps |

Rules (**decided**):

- Signals are computed from the request at the start, from the covered part of the plan's `spec.md` (above the
  divider recognized by the spec parser) at `plan` and `questions`, from the diff after the build, and by CI on
  the trusted base. If the spec cannot be parsed or has no divider, the core scans the whole text. The scan uses
  only request path rules, without a judge, and ignores paths under `.adlc/changes/`. Path matches record
  `from: request`. An unreadable or invalid current signal config adds `sensitive-code` from `repo-config`.
  An unreadable base or base config can refuse `base-config-unreadable` at `plan` and `questions`.
  During a run a signal can be added, never dropped.
  Signals from the checked statement chain are merged into the run before its steps are derived.
- **Proposed (#324).** For existing work the core computes diff signals at start from `B..H` and adds `existing-work`
  from `branch`, with or without a request. Request signals still apply. The planner cannot raise this signal.
  Owner kind changes no step or reviewer requirement.
- **Proposed (#420).** Only the core raises `existing-test-change`. It checks committed changes from the run's
  starting commit, or `B` for existing work. Only files that match a pack's `testFiles` globs count. Tests outside
  those globs are not checked by this rule. An existing test file counts if it is deleted, renamed away, or changes
  to or from a symlink. Otherwise, the old lines must remain an exact prefix of the new file, ignoring trailing
  blank lines in the old file. Appended lines count as a change if they contain a focus or skip marker from a pack
  whose `testFiles` match that path. The rule still trusts other appended code, such as hoisted mocks or top-level
  hooks. Normal runs treat the starting tests as passing; `base-proof` checks the base when required for existing work.
- **Proposed (#479).** Request rules match whole words, ignoring case and skipping paths and text in backticks.
  `connection`, `socket`, `websocket`, `realtime`, `offline`, `token`, `session`, `login`, `database`, `storage`,
  `cache`, `upload`, `API`, `endpoint`, `service` and `queue` raise `outside-dependency`. So do `connections`,
  `sockets`, `websockets`, `tokens`, `sessions`, `databases`, `caches`, `uploads`, `APIs`, `endpoints`, `services`
  and `queues`. If none match, `list`, `lookup`, `fetch`, `sync`, `record`, `lists`, `lookups` and `records` join
  the same request judgment. If that judgment is unavailable, add the
  signal. Diff rules check added lines for `fetch(`, `WebSocket`, `EventSource`, `localStorage`, `reqwest` and
  `redis` at identifier boundaries, not in paths or removed lines.
- **Proposed (#585).** A file that changes only dependency versions raises `dependency-change` from the diff
  instead of `behavior-change`. Such a file is a lockfile (`Cargo.lock`, `package-lock.json`, `npm-shrinkwrap.json`,
  `pnpm-lock.yaml` or `yarn.lock`) that is added, modified or deleted. It is also a modified `package.json` whose
  only change is to string values in `dependencies`, `devDependencies`, `peerDependencies`, `optionalDependencies`,
  `resolutions`, `overrides` or `pnpm.overrides`, with the same keys. Or it is a modified `Cargo.toml` whose only
  change is to `version` strings, or to `name = "<version>"` lines, in `dependencies`, `dev-dependencies` or
  `build-dependencies` tables, including their `workspace.` and `target.` forms. A major version bump is not a
  special case: the test command still runs in `build`. Any other edit, a rename, a binary file, a mode or symlink
  change follows the normal rules. Code in the same diff still raises `behavior-change`. The request judgment asks
  whether the request changes behavior rather than only docs, formatting, copy or dependency versions.
- **Proposed (#588).** The core and the gate raise `wide-change` from the diff when it has more than 500 changed
  lines, more than 20 files, or more than 3 modules. Tests (by the packs' `testFiles`), docs, lockfiles, generated
  files and exempt run data are not counted. Changed lines are the removed and added lines of each file's changed
  region; a binary file adds none. A module is the nearest folder that holds a `package.json` or `Cargo.toml` in the
  run base or the diff, or the root when only the root holds one, or else the path's first folder; a rename counts
  both sides. If the manifests cannot be read, the signal is added. `signals.wide-change` in the repository config
  can lower each limit, never raise it (§12). `size` is `deep` with `wide-change`.
- **Proposed (#586).** The core reads `linguist-generated` from the `.gitattributes` files of the run's base, never
  from the branch, so a mark the branch adds counts only after it merges. A `.gitattributes` file is never generated.
  If the marks cannot be read, no path is generated. A marked path counts as generated only when the same diff also
  changes a path that is neither marked nor exempt run data. Without such a change, a regeneration and a hand edit look
  the same, so every file follows the normal rules. A generated path raises no `behavior-change` or
  `outside-dependency` by itself; path rules such as trust roots still apply. It is not mutated (§6), and a review
  packet shows a stub instead of a diff of at least 16 KiB.
- Planning-phase core ticket writes compare against the last **core-owned** run fields: the signals and derived steps in run state,
  and the last core-sealed `tests.required`. A planner draft is not that baseline. The core normalizes draft run fields,
  including unknown draft signal ids, extra draft steps and a draft `tests.required`, before approval can advance.
  Against the core-owned baseline, rewrites may add signal ids and scheduled steps, including repeat checks, but cannot
  remove an existing signal or a scheduled occurrence of a step. `tests.required` may change from `false` to `true`,
  never from `true` to `false`. A rejected write leaves the ticket unchanged and names the next action. Late signals
  add requirements and may trigger re-approval, but never refresh the frozen planning ticket.
- The core checks `signals.json` against the current or previous SHA-256 digest in `state.json`, as well as its saved
  run base and starting HEAD. The digest detects changes to `signals.json` alone; it is unkeyed and cannot authenticate
  edits to both files. State files rely on the path rules, which are a guardrail, not a sandbox for code the agent runs.
  Mutation applicability uses these checked signals and the validated statement chain, never unchecked ticket fields.
  A `behavior-change` signal in either source, or a `test-first` statement for the run, requires mutation. Independently
  of the digest, the chain check refuses a schedule that omits pending mutation or review supported by this binary.
  A completed check or an explicit `not-run` statement retains the normal completion or unavailable-step path.
- When the classifier is unsure, the signal is added and the case is written as a lesson record.
- A repository can add a path-based signal, add steps to a signal, or switch a signal off for a directory. An
  organisation's policy can lock a signal.
- A signal engine is rules first (paths, file types, the diff), then one typed judgment for what rules cannot decide.
  The `judge` row in section 7.4 defines its model and fallback.

**Proposed (#5).** The exact rules for the four initial signals are the vectors in
`conformance/vectors/signals/`. Rules ignore only `.adlc/changes/<one segment>/<file>` where
`<file>` ends in `.json` or `.md`, with no deeper nesting. Other files there follow the normal rules.
Files whose names match `AGENTS.md`, `CLAUDE.md` or `GEMINI.md` under the case-insensitive matching
below are agent instructions, not exempt run data.
This signals rule is broader than the exact patch-id list in §9.2.
Built-in trust roots are
`.github/workflows/**`, `.github/actions/**`, `.gitlab-ci.yml`, `.circleci/**`, `.buildkite/**`,
`azure-pipelines.yml`, `Jenkinsfile`, `.adlc/**`, `CODEOWNERS`, `.github/CODEOWNERS`,
`docs/CODEOWNERS`, `.gitlab/CODEOWNERS`, `**/action.yml`, `**/action.yaml`, `**/Jenkinsfile`,
`.gitlab/ci/**`, `**/install*.sh`, `**/install*.ps1`, `**/AGENTS.md`, `**/CLAUDE.md`,
`**/GEMINI.md`, `.claude/**`, `.cursor/**`, `.cursorrules`, `.windsurfrules`, `.opencode/**`,
`opencode.json`, `opencode.jsonc`, `.mcp.json`, `.gemini/**`, `.github/copilot-instructions.md`,
`.github/instructions/**`, `.husky/**`, `.githooks/**`, `.pre-commit-config.yaml`, `lefthook.yml`,
`lefthook.yaml`, `.lefthook.yml`, `.lefthook.yaml`, `**/.gitattributes`, `.gitmodules`,
`**/.cargo/config`, `**/.cargo/config.toml`, `.github/dependabot.yml`, `.github/dependabot.yaml`,
`**/setup*.sh` and `**/setup*.ps1`.
A root listed without `**/` matches only at the repository root (for example `.claude/**`,
`.husky/**`, `opencode.json`, `.gitmodules`). A root ending in `/**` also matches the bare directory itself.
Every built-in root uses case-insensitive matching by Unicode full case mapping (uppercase, then lowercase).
Repository-configured paths stay case-sensitive. A mode change also counts when the path is a literal
directory prefix of a built-in root. For `**/` roots, only paths whose last component is the leading
literal directory count as parents (for example `.cargo` or `lib/.cargo`, not `lib`).
The run-data exemption above applies first. Deleted and renamed-away roots still raise the signal.
Repository settings cannot remove a built-in root.
Request rules also test each piece of a whitespace-delimited word split on characters other than
letters, digits and `./_-`, trimming trailing `.,:;`. This recognizes relative paths and Markdown links
to repository files, including line references and possessives. A URL is not parsed for a repository
path below `/blob/<ref>/`.
A step that a signal switches on but this version lacks gets a `not-run` statement with its reason,
and the run asks a person.

## 6. Steps

**Proposed (#15).** `certificate` is the core's closing action, not an agent step.
`certificate` puts the run's branch on origin at the certified commit, unless it is origin's default branch (§9.3), in the same atomic push as the run's refs, so `gh pr create --head <branch>` needs no push by hand.
After it, `pull-request`
runs last when available, unless personal `pullRequest.hold` is true (eval runs use `pullRequest` policy instead, §7.5). Its read-only check requires an open pull
request, including a draft, whose head repository matches the selected repository (ignoring case), whose head branch
is the run's branch, whose head commit is the certified commit, and whose description is not blank. HEAD and the run
branch must still name that commit. Pass the title and description inline; the step may write no file. A stale or
empty pull request names the command to fix it. Without an open match, a merged match asks the owner to stop;
otherwise the core names `gh pr create`. **Proposed (#461).** The check also reads the title and refuses a
title or description that holds a CI-skip marker anywhere, including code spans, fences, comments and folded blocks:
`[skip ci]`, `[ci skip]`, `[no ci]`, `[skip actions]`, `[actions skip]`, `***NO_CI***`, a `skip-checks: true`
line, and each token in the repository's `pullRequest.skipTokens` (§12). Matching ignores ASCII case and treats any
run of whitespace as one space. A squash merge can make the description the merge commit message, so the marker
would skip CI or deploys for that merge. The refusal never repeats the marker. It names only the field that holds
one, asks the agent to describe the marker in words, for example "the skip-CI marker", and names `gh pr edit`;
the agent asks the owner first when the owner wrote that text. A run without a recorded base reads the tokens of
the working tree only. The step's instruction says the same. Passing
writes no statement and finishes the run, waiting for the owner. There is no merge path or merge setting. An unavailable tail is silently omitted.

**Proposed (#23).** Choose rule reviewers once when review starts. Save the union with signal or explicitly listed
reviewers and each choice's reasons in `review.json`. **Proposed (#478).** If the initial diff changes a test named in
the current approved `## Changed tests`, or a possible moved destination described below, include the `tests` reviewer
even when no signal chose it. The choice and `why` preview name `approved-test` as a reason. Later rounds run reviewers that raised confirmed findings, on
the fix's diff. When a fix changes a listed test or a possible moved destination described below, the `tests` reviewer
also runs on that fix, even if it raised no confirmed findings. A later-round packet also lists, as
read-only context, the paths the run changed since its base before the fix. It carries the earlier diff of each file
the fix changes again and of the run's frozen tests, in that order of
priority; findings still cite only the fix's diff. These diffs are capped at 128 KiB of serialized entries. Entries drop
their diff, then are dropped, before context would exceed the packet's size cap, including its system prompt. Omit
`earlier` when empty. The same packet, family rule, verifier, fixer and stop rule apply to every reviewer.

**Proposed (#462).** The `tests` reviewer judges each new test against the behavior the change keeps, not only
against what it removes, and against the repository's test naming convention. Its packet adds `testNeighbors`: for
each test file the change adds, up to 20 sorted names of existing test files in the same folder at the run's base,
by the packs' `testFiles` globs. A test file counts as added when the base lacks it and the reviewed tree has it.
An added file without neighbors gets an empty list. The field is absent when the change adds no test file, and
other reviewers' packets and their recorded packet hash never carry it. When the field is present, the round records
a second `review-packet` evidence entry for the tests reviewer's packet, marked `"reviewer": "tests"`. A reviewer reads names only, not the
neighbors' contents; a neighbor name that the secret scrubber would change is left out.

**Proposed (#478).** When the current covered plan has `## Changed tests` and a person's approval covers its
digest, the `tests` reviewer's packet also carries `changedTests`: one `{path, reason}` entry per listed file, in
spec order, with the reason scrubbed like other packet text. An entry whose path the scrubber would change is left
out. If the optional packet lookup cannot read the plan or approval, it leaves the field out and does not itself stop
review. The separate existing-test gate and evidence-chain checks may still refuse before review. The field adds the
tests reviewer's second `review-packet` evidence entry, as `testNeighbors` does. The reviewer
compares each listed file's diff in the packet with its reason and flags a change that goes beyond it, such as a
removed or weakened assertion when the reason is a rename. It cites the test file and a new-side line of the
change. The field is absent without that section, and other reviewers' packets and their recorded hash never carry
it. Git does not prove a rename: when an approved source is absent from the reviewed tree or was absent in an earlier
round, each changed test path added since the base is a possible destination. This includes a source that existed when
the run started but was not in the review base. The tests packet lists those paths in `testMoveCandidates`, with the
missing approved source paths in spec order. The reviewer uses their reasons from `changedTests` and treats these as
candidates, not proof that a destination was approved. An unrelated new test may be included when a source is missing.
In later rounds, earlier context includes a candidate source's earlier diff only when it fits after fixed and frozen
context; the same size and scrubbing limits apply. No candidates are added when every approved source has remained present.

**Proposed (#479).** The `tests` reviewer reads `## Outside states` against the diff. It flags each state with no
test and no reason, and flags a missing section if the diff touches an outside dependency.

**Proposed (#200).** Without a provider key, review dispatches one fresh-context `reviewer.<id>` through the harness
at a time. Each reviewer reads only its prepared packet and writes a strict findings answer. The main agent commits
only the answer paths, then calls `done`. The core validates the answers before the normal verifier and fixer loop.
With a key, reviewers still run through the provider in parallel. The route stays fixed during a round. Second opinion
and typed judgments do not gain a harness route here. A failed provider round needs its key restored; otherwise ask
the owner to stop this run and start a new one. The statement records the mapped gateway model from the reviewer
dispatch, or `unknown` with missing `reviewer-other-family` when no model was mapped. The core cannot prove which
model the harness used.

**Proposed (#5).** No signal gives the `minimal` step. A step that a signal switches on but this
version lacks gets a `not-run` statement with its reason, and the run asks a person.

Every step has the same shape: an instruction of at most 300 words, what the agent may write during it, and a check that
**the core runs itself** before it moves on (**decided**, spike 6: an agent once reported done without running the tests).

| Step | The agent does | The core checks | When |
|---|---|---|---|
| `minimal` (**Proposed #5**) | Makes the change and commits it | The signals of the diff; new ones add steps; done requires a clean tree | No signal |
| `plan` | Writes and commits the ticket and the spec | Rule checks: fields present, each done-when line has a check, checks can run and none repeats the test command; run folder clean after core updates | Any signal |
| `questions` | Relays the core's questions, recommended answer and reason; submits the answers; commits plan files | Each planner question has exactly one recommended answer and a one-line reason; every answer is linked to a spec change or marked no change; run folder clean after core updates | `unclear-request`, or the planner needs a decision |
| `plan-approval` | Shows the approval request; commits any changed plan files | A person's `plan-approval` statement, from the terminal or the chat prompt, whose digest matches the covered text; run folder clean after core updates | Approval signals; technical ones go to an engineer when the owner is not one |
| `premortem` | Lists the causes of a possible failure (capped) | Each accepted cause has a failing test planned | By signal |
| `design-loop` | Builds, shows a preview, takes tweaks, repeats | The owner says it looks right | `ui-change` |
| `test-first` | Writes the failing test | The test command fails, format checks pass on changed tests, and opted-in static checks report no errors on them except those the pack allows; then the tests are frozen | `behavior-change` |
| `base-proof` (**Proposed #324**) | Calls `done`; repairs tests only if proof is refused | The base passes, then fails with the branch's changed tests; freezes tests, config and ticket | `existing-work`; replaces `test-first` |
| `build` | Changes the code | The test command and every done-when check pass; frozen tests are unchanged | Any signal |
| `static-checks` | Nothing | The language packs' static checks and adlc-lint | Always |
| `mutation` | Strengthens tests that mutants survive | New tests pass lint before freezing; changed files pass static checks and lint; no surviving mutant on the changed lines, or each one is explained | `behavior-change`, including `base-proof` runs (**Proposed #324**) |
| `review` | Dispatches harness reviewers when keyless, then the verifier or fixer; commits their allowed changes | Validates reviewer answers; a verifier confirms or dismisses each finding | By signal |
| `second-opinion` | Nothing | A model of another family reviews; if it cannot run, the statement says so | By signal |
| `certificate` | Nothing | Writes and signs the final statement, pushes the refs and the run's branch unless it is origin's default branch (§9.3) | Always (a minimal one with no signals) |
| `pull-request` | Writes the description and opens the pull request | An open pull request at the certified commit has a description; the tool never merges | Unless personal `pullRequest.hold` is true |

**Proposed (#487).** After the plan files are committed, `done plan` resolves the test command against the
ticket's scope if the derived run includes `test-first` or `base-proof`. If none resolves, the core keeps `plan`
open and asks `test-command`. The options come from the same detection as `init`. The core recommends a command
only when it detects exactly one. The owner can type a different command. The core trims surrounding whitespace,
then requires a nonempty single line without control characters.
The core validates the configuration, refuses a dirty `.adlc/config.json`, and commits only that file on the run
branch with Git signing unchanged and hooks skipped. It keeps the other settings and derives any trust-root
signal before approval. Away mode does not answer this core question. Eval uses its question policy to answer or stop.
If the question is still open but the branch's committed config supplies a command, `next`, `done` and `answer`
take that command without committing again. To correct a valid answer before approval, edit and commit
`.adlc/config.json` on the run branch, then call `done` or `next`. The approval prompt shows the current committed command.
On an existing-work run, only commits that change test settings may touch the config before approval, and only
after the core has asked this question.

**Proposed (#362).** Naming an issue does not add steps by itself. The planner reads `issue.md` from the run
folder as quoted data, not instructions. The core skips the request-text judgment for `unclear-request`
only after a successful issue read. On the `minimal` path, a successful read adds the absolute path to
`issue.md` to the packet, with a note to read it as data before changing anything.

**Proposed (#420).** Before each checked step, including fixes checked at `static-checks`, `review` or `second-opinion`,
the core records any `existing-test-change`. It refuses if the approved `## Changed tests` does not name each affected
file and give a reason. Restore the existing tests and put new tests after them, commit, then call done. Restoring
the tests does not drop the signal. Retry the refused check, then finish the remaining steps, including any
mid-run `plan-approval` the signal scheduled. At that approval, the owner can choose Change to revise the spec;
the ticket and frozen tests stay locked.
**Proposed (#478).** A build that changes only listed test files passes this check and schedules no further
`plan-approval`: the approval that covered `## Changed tests` already covers them. The `tests` reviewer then checks
each listed reason against that file's diff (§6 review).
To rewrite a test that is not covered by approval, start a new run and get the change approved. For existing work,
`plan` refuses before approval unless it names each affected test file in `B..H`; revise the plan, not the tests.
A `minimal` run with this signal must name the affected files in its plan, get approval, and build before it can close.

**Proposed (#464, #465).** Two settings change who settles `plan-approval`. Both are off by default, and eval runs
ignore both (§7.5). With both off, the approval request, the packet, the chat prompt, the statement and the gate are
unchanged; [`plan_review.rs`](../crates/adlc-core/tests/plan_review.rs)'s `off_keeps_the_approval_packet` pins the
packet byte for byte.

- **Team review (#464).** When team review is on (§12), the approval request that opens for a covered plan first opens
  that plan for review on the host. The core pushes `refs/heads/<run branch>` to HEAD, fast-forward only, through
  the publication rules of §9.3. It then posts a comment on the open pull request of that branch, or opens a draft
  pull request against origin's default branch when there is none. The text shows the covered plan as the chat prompt
  renders it, its digest and the plan commit, and asks the named reviewers to read it; it requests their review on the
  host. A reviewer approves by submitting an approving review of that commit. It counts when its author is a `User` account, is neither the pull
  request's author nor the user of the core's token, is one of the named reviewers when any are named, and the author's latest decisive review of that
  commit is still the approval. While no review counts, the approval question stays open but neither approval source
  signs: both refuse `team-review-pending`, naming the pull request and
  `adlc-next approve --without-team-review`. The packet carries `planReview` (§7.2) and no `approvalPrompt`.
  `next`, `done` and `approve` read the reviews again; a failed read keeps the wait and says why, and is never an
  approval. Once a review counts, both sources sign as before. A changed covered plan pushes again, asks again on the
  same pull request, and needs a new review of the new commit. The core never rewrites a pushed commit and never
  forces the branch. A run on origin's default branch, a detached HEAD, a missing token or a failed push or host call
  records the failure in the review state and leaves only `--without-team-review` to continue. When the core opened
  a draft pull request, the `pull-request` step names it: update its description with `gh pr edit` and mark it ready
  with `gh pr ready`, instead of `gh pr create`; in that step the guard allows both commands only with no target or
  that pull request's number. The covered plan
  becomes visible on the host before the code; a repository that must not show it keeps the setting off.
- **Express lane (#465).** With personal `approval.express` on and team review off, the core approves the plan itself in
  the `done` that would open the approval request, and moves on without a `plan-approval` packet. It does so only when
  the ticket's `size` is `standard`; the run has none of `sensitive-code`, `trust-root-change`, `unclear-request`,
  `existing-work`, `existing-test-change` (or `hard-to-undo`, once it exists); the covered spec has no
  `## Changed tests` or `## Outside states` section (**Proposed #479**); and the plan and decision checks that a
  person's approval runs all pass. Otherwise the request opens for a person as usual. Every reason that schedules
  `plan-approval` in a real run today is one of these
  conditions, so express does not fire in today's real runs; it applies when a later rule schedules approval for a
  run without risk. The statement is the person approval's statement, signed by the run's signer with
  `Adlc-Actor: express` (§9.3). The answer, the `plan-approved` event (`source: "express"`) and `status` record
  `by: express`, so nobody reads it as a person's approval.

**Proposed (#234).** When `behavior-change` is the run's only known signal when `test-first` passes, the builder that `test-first` dispatches
continues into `build` in the same session. In every run, the builder that passes `build` keeps calling `done` through
`static-checks` and `mutation`. The core names the builder (§7.4, §13); every check is the same as for two dispatches.
A signal found in the diff at `build` only adds its steps; it does not undo the join. The builder still hands back before review.

**Proposed (#324).** In a run for existing work, the first `done` of `plan` reads owner and intent once (§7.2),
before dispatching the planner. The planner may change only this run's plan files. Plan approval is always required.
When the request asks for extra work, add and commit its tests during `base-proof`, after approval. They join the
changed tests proved against the base and frozen before `build` makes them pass.
`build` starts with "Call done. Only change code to make a failing check pass; never change the frozen tests."
Static checks, lint, test scopes and mutation measure from `B`, not the starting HEAD.

`base-proof` runs only on `done`. Changed paths in `B..HEAD` matching the packs' `testFiles` are its tests, including
deleted and renamed-away paths. A behavior change needs at least one changed test that still exists at HEAD,
in both the core and the gate.
The core exports raw base objects through an isolated git folder sharing only the object store. It runs no clone
hooks, filters or lazy fetch. LFS objects stay pointers; submodules stay empty folders. The selected test command
comes from the current config and the whole diff's scope (§11.1), and runs without a shell in that temporary tree.
Run A uses the base alone. Run B uses a fresh base export and overlays committed regular test files from HEAD,
including deletions. Only the cargo target folder may carry over from Run A. Test symlinks
and symlinked parents refuse. On non-Unix hosts a base containing any symlink refuses. Both runs share the step budget.

With intent source `request`, if a pack test path changed in `H..HEAD`, Run C compares two isolated exports after
A and B. C1 runs the same selected command on recorded head `H` alone and must pass. C2 uses a fresh export of `H`
with only the `H..HEAD` test-file changes overlaid, including deletions, under the same regular-file and symlink
rules as B. The new tests must fail on H's tree where H's own tests pass. C2 must exit nonzero, including a reported
test failure or a build failure. A timeout or signal in either run is not proof. Both use the same remaining step
budget, with no new timeout, and log to `output/base-proof/run-c1.log` and `output/base-proof/run-c2.log`.
A nonzero C1 exit refuses `base-proof-red-at-head`:

> The commits' own tests fail at their head, so a new test's failure cannot be told apart from theirs.

Next: "Make the commits' tests pass, commit, then stop this run and start again, or drop the request's extra work."

A zero C2 exit refuses `base-proof-passes-at-head`:

> These new tests already pass, so they prove nothing about the extra work.

Next: "If the request asks for more than the commits do, make a test fail until `build` writes the code, then call
done. If it does not, stop this run, commit these tests, and start again."

No test path changed after `H` means no Run C. In that case extra requested work is guarded only by the approved
`Check N`, not a failing-at-HEAD proof. Other intent sources never use Run C.

| Run A | Run B | Result (**Proposed #324**) |
|---|---|---|
| Passes | Fails with a reported test failure | Proof, `test-report` |
| Passes | Fails without a reported test failure, including a load or build failure | Proof that the tests need the change, `no-test-report`; not proof of an assertion failure |
| Passes | Passes | Refused: "The tests pass on the base, so they prove nothing." Add or strengthen a failing test |
| Fails | Not run | Refused: rebase onto a green base and start again, or stop |
| Times out or receives a signal | Not run | Refused; no proof |
| Passes | Times out or receives a signal | Refused; no proof |
| Tests are not required and no request test changed after H | Neither run executes | `no-tests-required`; freeze ticket and config, with no test claim |

The same failed-test reports described below in §6 count for `base-proof`, vitest included. `base-proof` keeps only
the last 4 KiB of output, so a longer vitest report loses its banner and gives `no-test-report`.

Before freezing, the core checks that tracked base content and overlaid tests did not change during the commands,
and that checkout tests and config still match. A, B, C1 and C2 never write the checkout.
The core attempts to remove the
temporary tree on every return. Raw command logs stay under `<run dir>/output/base-proof/`; structured evidence is described in §9.2.
The outcomes and boundaries are pinned by [base-proof vectors](../conformance/vectors/existing-work/base-proof.jsonl)
and [pack scenarios](../crates/adlc-packs/tests/base_proof.rs).

**Proposed (#417).** If `minimal` checks a new commit with changes outside tests and this run's planning folder,
the core records that commit, regardless of which signals the change raises.
If a later step adds `test-first`, the core also records that step's commit if it has new changes outside those
paths. The run's starting HEAD must precede the last recorded commit, and that commit must still be in HEAD's
history. Only tests and files in this run's planning folder may differ after that commit and before `test-first`.
Run A tests the starting tree alone and must pass. Run B tests a fresh export of that same tree with the committed
test-first files overlaid and must fail. A timeout or signal is not proof. The two runs use the same isolated exports
as `base-proof`, never write the checkout, and share the `test-first` budget with the pre-freeze checks. Logs go to
`output/test-first/run-a.log` and `output/test-first/run-b.log`. This does not change the freeze or `build`: the
tests and Appendix checks must still pass on the final tree. Other `test-first` runs still require failure at HEAD.
If a later step moved the boundary and Run A exits nonzero, the normal failure-at-HEAD check may pass `test-first`
instead. It does not record base-proof evidence.
An allowed test skip freezes without running either proof or recording proof evidence.

**Proposed (#479).** Before `test-first` can pass, each state in `## Outside states` must name a test file changed
in the committed diff, or give a reason it cannot happen. A test file must match a pack's `testFiles` globs. The
refusal lists uncovered states. Write the tests, or give a reason in the plan and get it approved. This check
matches files; the `tests` reviewer checks the tests against the listed states.

Before freezing, `test-first` runs each `"kind": "format"` static check of a pack whose `testFiles` match a changed test
file. It selects each command by the pack's static check resolution rule (§11.1).
`{files}` expands to that pack's changed test files that still exist.
If a check fails and its output names a changed test file, the step is refused and nothing is frozen. The next action
names the command and asks the builder to format the tests, commit and call done.

After format checks, `test-first` runs non-format static checks with `testFirst` from the same packs. It runs commands
using the same resolution rule, without adding file arguments unless the command uses `{files}`.
The default TypeScript command runs `tsc` on the whole project using its `tsconfig`.
The core filters diagnostic lines by their source file.
Line-based errors on changed test files are refused unless the diagnostic after its file and location starts
with an `allow` prefix. The TypeScript pack allows TS2305, TS2307, TS2459, TS2460, TS2614 and TS2724 only when
the reported module specifier starts with `./` or `../`. TS2306 reports a resolved path, not the import specifier, so
it is not allowed. The pack also allows TS2339, TS2551, TS2554, TS2555 and TS2353. TS2339 and TS2551 can hide a
typo on an existing type; this is an accepted trade-off.

The Rust pack runs Clippy on the whole project. Its output is grouped by diagnostic header when a located error
has a `--> path:row:col` line. Only errors count, and only the first such line in each error gives its primary
location. On changed test files, the pack allows E0061, E0412, E0422, E0423, E0425, E0432, E0433, E0560, E0599
and E0609. A block containing `undeclared crate` or `unlinked crate` is refused even if its header is allowed.
E0432 and E0433 can still hide a typo in an external crate path; E0599 and E0609 can hide a typo on an existing type.
E0308 (mismatched types) and Clippy lint errors on changed tests are refused. A refusal shows the error block,
subject to the diagnostic output limit. The final `static-checks` step does not apply these exceptions.

The Rust and TypeScript packs run `security-lint` on changed tests at `test-first`. A replaced lint check runs its
replacement command for the changed tests, and the always-on common rules still run in process. A replacement that
compiles code can refuse a test for code not yet written; lint replacements have no allow list. For in-process lint,
error findings on changed test files refuse the step; lint rules still decide whether they apply to tests. The refusal
shows the check, command and failing lines, and asks the builder to fix the tests, commit only the test files and call done.

Failures in static checks only outside changed test files and static check programs that cannot start or are not found
pass through to `static-checks`. At `test-first`, setup detection applies only to the test command run in the working
checkout: a missing test program or missing pack tool in its failure output (§11.1) returns `setup` without freezing
files or proving a failing test. Static checks at `test-first` get no setup preflight or output scan. Test commands
in exported base trees, including the base runs at `test-first` and `base-proof`, do not use setup detection.
Changing the tree, changing frozen inputs during a check, or running out of the step budget refuses the step and
freezes nothing. A skipped `test-first` runs none of these checks.

`test-first` freezes the whole ticket, tests and repository config. Build preparation without `test-first` freezes the
ticket and config too. Mutation requires tests when either the sealed ticket's `tests.required` or the core's verified
`tests_required` context requires them. A late test requirement still runs mutation when the frozen planning ticket
records a skip. Editing the ticket to waive tests is refused before a cache or skip can be used.

**Proposed (#487).** If an older run reaches `test-first` without a test command, the refusal and handover
show the JSON to add, with the detected command if available. They suggest `init` only when no config exists
at the freeze base or in the checkout and exactly one command is detected. Commit only `.adlc/config.json`,
answer `retry` if handed over, then call `done test-first`. If the committed config lacks a command or that handover
is open, the guard allows file tools and scoped staging and commits for the normal test paths and the real
`.adlc/config.json` path (no links to or from the config). Shell writes such as redirects and unscoped commits are refused.
During repair, a shell may also run `git status` or `git -C . status`, with optional `--short`, as one literal command
from the repository root. Assignments, redirects, chaining, wrappers, other options and other Git folders do not qualify.
Git config may run helpers, and an inherited Git environment may select a different repository. This check is not a sandbox.
The repair changes the guard, not the step packet's instruction, dispatch or `mayWrite`.
On retry, the config may differ from the run's freeze base only by adding the test command. Once the check
passes, normal freezing applies. If `init` adds other defaults or edits `.gitignore`, keep only the test command
change.

**Proposed (#324).** After `test-first` or `base-proof`, frozen files stay unchanged. `base-proof` freezes deleted
tests as absent too. Even without required tests, its passing statement is required before build or static checks;
skip preparation cannot replace it.

Before the baseline, mutation lints new test files added since build and not already frozen. It uses the packs' opted-in
lint documents plus the always-on common rules, matching `test-first` for the built-in packs; a replaced lint check uses
only common rules in process.
An error finding refuses the step without changing the freeze. A reasoned ignore is accepted and listed for review.
A deadline cut freezes nothing. If lint began with at least half the 540 s step budget left and the call recorded no
clean file, it returns a counted `not-ready` refusal naming the test and asks the builder to split or simplify it.
Otherwise a cut returns progress and asks the builder to call done again. The run remembers each clean file by its bytes'
digest, the lint assets and the binary version; an edited file or changed key is checked again.
Lint checks the deadline before each file, document, rule, linter preparation and lint file read. After recording at least
one clean file in a call, it stops with `call done to continue` if less than 60 s remains before the next file, preparation
or handoff. Thus later mutation work starts with at least 60 s left when this call linted a file; a call that only reuses
clean records has no reserve cut. Before either lint read, lint checks the file size and refuses a test over 4 MiB, even
when no text rule applies, asking the builder to split or shrink it. Each read is limited to 4 MiB and checks size again in
case the file grows. The earlier integrity snapshot may already have read the file.

The 2 s lint margin and 60 s handoff reserve are not proven bounds. A linter preparation may compile multiple grammars;
each compile, a lint file read up to the cap, a text rule over input up to the cap and the progress-file write can run past
the deadline. Older mutation work, including integrity snapshots, `frozen.verify`, snapshot, freeze and summary after the
mutator loop, also has unbounded operations (#610).

The conformance checks are `mutation_new_test_lint_error_refuses_without_freezing`,
`mutation_new_test_pack_lint_error_refuses_without_freezing`, `mutation_new_test_reasoned_lint_ignore_passes_and_freezes`,
`mutation_lint_cut_records_clean_files_and_resumes`, `mutation_lint_rechecks_an_edited_recorded_file`,
`mutation_lint_reserve_cuts_after_first_file_and_resumes`, `mutation_lint_reserve_cuts_after_last_file_before_handoff`,
`mutation_lint_all_cached_does_not_require_handoff_reserve`, `mutation_oversized_new_test_is_refused_without_freezing`,
`mutation_lint_cut_without_progress_after_full_budget_is_counted`, `mutation_lint_rejects_growth_before_post_lint_read` and
`mutation_lint_rejects_oversized_before_lint_read` in
[`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs).

The mutation step's intended hard deadline is the start of the check plus the 540 s step budget, subject to the unbounded
operations above. The baseline and
every `syntaxCheck`, including on resumed calls, share that deadline. Every mutant, the first included, receives
`min(full per-mutant limit, time left)`. No mutant starts when no time is left. A budget-cut mutant stays `pending`
for the next call, never counted as caught. The pinning tests are
`no_mutant_runs_past_the_hard_deadline_even_with_a_longer_full_limit` and
`a_cut_first_mutant_stays_pending_and_the_next_call_finishes_it` in
[`run_loop.rs`](../crates/adlc-mutator/tests/run_loop.rs), and
`slow_cached_baseline_does_not_stretch_a_call_past_the_step_budget` in
[`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs).

A call with pending mutants returns `not-ready`. It does not count as a try when it resumed the saved run with the
same cache key and finished more mutants in this call. Progress keeps any earlier try count and starts a new nudge
count for the step (§7.2). A fresh run (including a new commit or binary) counts as a try even when it finishes mutants.
A call that finishes none also counts. Each cache key allows at most N−1 progress calls for N mutants; the first call
with a new key counts. The real-check pinning tests are
`same_key_check_that_finishes_the_next_mutant_reports_progress` and
`different_key_check_that_finishes_a_mutant_counts` in
[`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs).
When a mutant started but none finished, the refusal names
the pending mutant, its full limit and the time it received. Its next action says to call done to continue; if it is
cut again, it may hang longer than one call allows, so reduce the load or ask the owner to stop the run. This is pinned
by `call_that_finishes_no_mutant_names_it_and_the_next_action` in
[`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs). When no mutant received time,
the refusal says no time was left after the baseline and `syntaxCheck`. Its next action says to call done: the next
call reuses the saved baseline and gives mutants nearly the whole budget. It does not suggest a mutant hung.
This is pinned by `no_time_for_mutants_explains_setup_and_the_saved_baseline_without_hang_guidance` in
[`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs).

The per-mutant limit is `max(60000, 5 * baselineMs)` milliseconds. `result.json` saves `baselineMs` under the same cache
key as the outcomes before mutants run, so later `done` calls reuse the unchanged passing baseline and give mutants
nearly the whole budget. The key includes the binary version, source
snapshot, selected test command (§11.1) and pack assets. Each attempted mutant records `timeoutMs`, the limit it received. A `timeout`
counts as caught only after the **full** per-mutant limit; a timeout caused by a shorter remaining batch budget stays
pending. The test command and any classification check share that limit.

Outcomes are `killed` (tests fail and either report a test failure or the pack's `syntaxCheck` passes), `survived`
(tests pass), `invalid` (the mutated source does not parse), `unviable` (tests fail without a reported test failure and
`syntaxCheck` fails), and `timeout`. A reported test failure proves the mutant compiled: accept libtest's failed-test
count above zero, Node's TAP/spec assertion diagnostic within a failing test record, or a complete vitest summary.
A vitest report must have exactly one `RUN  v` banner as its first non-empty captured line. Its `Tests` failed count
must be above zero and match both the `Failed Tests` count and the number of `FAIL` test headers. Each failed test
must show an `AssertionError`; grouped headers may share that diagnostic. A failed-test count alone does not prove
the file loaded. Reject `Failed Suites`, `Errors`, failed `Type Errors` and load, syntax or transform diagnostics.
Colour codes are ignored. A vitest import or transform failure falls back to `syntaxCheck`, including a dynamic import
reported as a failed test. Mutation test runs keep the last 64 KiB of output for this. A TAP `not ok` alone can be a
build/import failure and is not enough. Read only the current command's captured output; unknown or truncated reports
fall back to `syntaxCheck`. This is pinned by `reported_assertions_skip_classification_but_build_failures_do_not` in
[`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs). `unviable` is counted separately,
not as a fault caught by tests. Only unexplained survivors block a completed mutation step. The Rust
[`type-error-is-unviable` vector](../conformance/vectors/mutator/rust-test-repo.jsonl) pins that distinction.

Before writing a mutant, `restore.json` records `originalSha256` and `mutantSha256`, and `restore.bin` saves the original
bytes. The original bytes and their directory entry are synced before publishing the synced journal by rename
(directory syncing where supported). Mutant writes and restores atomically rename a same-folder temporary file, then
set the final file's timestamp. Recovery refuses a `restore.bin` that does not match `originalSha256` with a next action
and leaves the source untouched. Recovery
restores only when the source still matches that mutant. If it already matches the original, recovery only clears
the journal. Any other content is refused with a next action so later edits are not overwritten. A restored file's
last-modified time is the real current time, not the future time used to invalidate build caches for a mutant.

**Proposed (#483).** Three rules make the step cheaper without making a kill easier to get.

- **Related tests.** A mutant runs only the tests that cover its file when the pack can name them, and stops at the
  first failure the runner reports. The TypeScript pack does this when the selected test command's words end in
  exactly `vitest run` (it runs `vitest related <file> --run --bail=1` with the same words before `vitest`) or in
  exactly `jest` (it appends `--findRelatedTests <file> --bail`), when the words before the runner are nothing or
  one of the pack's `mutation.relatedPrefixes`, such as `npx` or `pnpm exec`. Other packs, including Rust, have no related form
  yet, so their mutants run the selected command. Before any
  mutant uses a related command, that command runs once on the unmutated tree under the same deadline; it must pass
  and, for TypeScript, find a test. Otherwise, and for every other command, the mutant runs the selected test
  command. The related baselines are saved with `baselineMs` under the cache key. A related run is a subset of the
  selected command's tests, so a mutant it does not kill is `survived`: this can add survivors. A kill needs a
  related command that passed on the unmutated tree.
  Each attempted mutant records `tests` (`related` or `selected`) and the command it ran.
- **Carry-over.** When the cache key changes, a `killed` outcome from the saved result carries over only when all of
  these hold: the binary version, the selected test command and the pack assets are the same; the snapshot of every
  Git-visible file except pack test files and the run's `mutation.json`, with the run base and file modes, is the
  same, so the mutated file is unchanged too; every test file in the saved snapshot still exists with the same bytes
  (new test files may be added); at least one test file was added; and no test file is a symbolic link or resolves
  outside the repository. Each added file must be named like a test (for a pack with `mutation.addedTestNames`, a
  name those globs match, such as the TypeScript pack's `*.test.*` and `*.spec.*`; otherwise any file the pack's
  `testFiles` match), must not sit under a folder its pack lists in `mutation.addedTestForbiddenDirs` (the
  TypeScript pack lists `__mocks__`), and
  must not share its path without the extension, ignoring ASCII case, with another file, because a runner may load
  it in that file's place. Text appended to an earlier test file can disable the test that made the kill, so any
  edit to one runs every mutant. A carried mutant keeps its saved outcome,
  command and time and records `carried: true`. Survivors, `pending`, `invalid`, `unviable` and `timeout` mutants
  run again. When any condition fails, every mutant runs, as before. The baseline always runs again for a new key.
  The saved result is run state under the path rules, not a signed record.
  Packs are data: the TypeScript forms live in the pack's `pack.json` under `mutation.related` (`endsWith`, `args`
  with `{file}` for the mutated file as one word, `requireTest`), with `mutation.relatedPrefixes`,
  `mutation.addedTestNames` and `mutation.addedTestForbiddenDirs`. The manifest loader refuses unknown or malformed keys. The mutation code holds no language-specific form.
- **Test files are not mutated.** A changed file that its own pack's `testFiles` match is not mutated. The TypeScript
  pack's `testFiles` also match `*.test.tsx`, `*.spec.tsx`, `*.test.jsx` and `*.spec.jsx`; the Rust pack's also
  match `**/tests.rs`. `result.json` lists each such file under `skipped` with reason `test file`.
- **Generated files are not mutated (Proposed #586).** A changed file that counts as generated under §5 is not
  mutated. `result.json` lists it under `skipped` with reason `generated`.

The step-input key now covers every other file in the run folder too; only `mutation.json` is left out, as the
carry-over check needs. The summary, `status` (`mutation`) and the passing statement's `mutation` evidence record report `selected` (the
mutants generated), `run` (attempted in this call), `carriedOver`, `skipped` (files, by reason) and `ms` (time
spent in this step across calls, including a call that only reads a complete saved result). Only a passing
statement carries the evidence, from this call's totals. The hard deadline, the per-mutant limit and the `not-ready` progress rules above
are unchanged; a carried mutant counts as finished before the call, not as progress.

**Known limit (#483).** A new test file that changes how other tests run, such as a global setup file a runner's
config picks up by name or a shared mock in a runner without test isolation, can keep a kill that would not happen
now. Runner config and setup files that are not pack test files are code: changing them runs every mutant. Inputs
Git does not see, such as ignored files, installed dependencies, build output, the toolchain and environment
variables, are not in the comparison, as for the cache key.

**Known limit (#328):** a hanging mutant whose full limit exceeds one step budget cannot be classified. It stays
pending across calls until the run reaches the owner through the normal try limit.

**Known limits (#78):** the TypeScript pack's `syntaxCheck` uses `--noCheck`, so a type-only failure still counts as
`killed`, not `unviable`. A mutant whose rebuild alone exceeds the full limit is recorded as `timeout`; that is not
proof that a test assertion caught it. When tests fail and classification exhausts the shared limit, the full-limit
`timeout` counts as caught without a viability decision, never as a compile failure. This is pinned by
`slow_classification_counts_as_timeout_without_a_viability_decision` in
[`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs). The other limits are pinned by `type_only_failure_is_still_killed_with_no_check_syntax_check`
in [`typescript_mutation.rs`](../crates/adlc-packs/tests/typescript_mutation.rs) and `recorded_timeout_uses_the_full_limit`
in [`mutation_pack.rs`](../crates/adlc-packs/tests/mutation_pack.rs).

Smaller steps named in the signal table (`consumer-list`, `rollback-note`, `removal-check`, `advisory-check`,
`visual-check`, `split-offer`, `consent`) follow the same shape.

Review (**decided**): one full round; a re-review of each fix's diff with the reviewer that fits; then fix what that
finds. The number of rounds is a repository setting. Lows become follow-ups. A high or critical finding that the verifier
dismisses needs a person. After the last round the run hands over to a person, who answers `another round` or `stop`
(#303). `another round` raises that step's rounds limit by one and re-reviews the last fix like any other round; a clean
round passes the step with a passing statement, and a later limit asks again. Each answer grants one round. Other
handovers, such as a dismissed high finding, offer only `stop`. This holds for `review` and `second-opinion`.

A fix after the review passed stays on the same pull request and is reviewed on its own diff (**decided**).

**Proposed (#480).** A failing review test rerun counts as a not-ready try and keeps the fixer open. After a
code-changing review fix passes review, build reopens with the full `test.command`, followed by the scheduled
static checks and mutation before certification. Review reopens only for code that changes again, and checks only
that new diff. A reopened round at the limit also needs an owner decision.

**Proposed (#309).** Before mutation passes, it runs the packs' static checks and lint on files changed since the tree
of the latest passing static-checks statement, or the build tree if there is none. It keeps the new-test lint and freeze
checks. No changed files means no extra static checks. Mutation's passing evidence names the tree used to select those
checks. When review or second-opinion passes, or the owner accepts a second opinion that did not run, a changed tree
reopens build and its scheduled checks before certification. The checked tree is the latest passing mutation tree only
when its evidence names the latest passing static-checks tree; otherwise it is that static-checks tree, or the build tree
if there is no passing static-checks statement. A mutation-added test alone does not reopen build. The check commands use
the same frozen config, overrides and scripts as static-checks, within mutation's own step deadline. Pack checks such as
`tsc --noEmit` or clippy check the whole project, and they run on each mutation `done` with changed files. A failure keeps
mutation open for the builder. `verify` may still warn about stale build and static-checks patch IDs after mutation adds
tests; #622 tracks that gate change.
The conformance checks are `mutation_added_test_does_not_reopen_build_contract`,
`mutation_static_failure_keeps_mutation_open_contract`, `mutation_checks_a_file_restored_after_static_checks_contract`,
`review_pass_rechecks_a_tree_changed_since_build_contract` and
`accepted_not_run_second_opinion_rechecks_changed_tree_contract` in
[`core.rs`](../crates/adlc-conformance/tests/core.rs).

## 7. The core's interface

### 7.1 For people

**Proposed (#235).** `adlc-next init`, with no arguments, adds missing repository test, signing and model settings
from root manifests and git identity (§12). It reports detected packs; pack selection has no configuration key.
Outside a git working tree it refuses `no-repo` and names the next action. Extra arguments are a usage error.
When git ignores files under `.adlc/changes/`, `init` appends to the root `.gitignore` the fewest lines that un-ignore
them (`!/.adlc/changes/` and `!/.adlc/changes/**`, preceded by `!/.adlc/` and `/.adlc/*` when `.adlc/` itself is ignored),
says so, and never stages it. When a nested ignore file decides, it warns and names that file and line.
It reuses repair lines already present, moving them to the end when needed instead of adding duplicates.
When run documents are not ignored, it leaves the root ignore file alone.
`adlc-next doctor` also checks git signing configuration, `AI_GATEWAY_API_KEY` and `gh auth status`, without showing
the key or authentication output. Each prerequisite prints `<name>: ok` or `<name>: missing: <what>. Fix: <command>`.
`gh auth status` gets five seconds; a stall prints `gh-auth: missing` (**decided**, #260).
**Proposed (#400).** When authentication fails and `GH_CONFIG_DIR` is set, the line names that folder and suggests
pointing it at the login or running `gh auth login`. Otherwise, when `XDG_CONFIG_HOME` is set, it names
`$XDG_CONFIG_HOME/gh` and suggests setting `GH_CONFIG_DIR` or signing in. Empty variables count as unset.
Missing prerequisites exit zero; plugin, config-folder and
PATH failures still exit one. New checks appear before the signing-key limit note; `OK`, when printed, stays last.
`run-documents` reports whether `.adlc/changes/` can be committed in the current repository, using git's own ignore
sources, including `.git/info/exclude` and `core.excludesFile`.
A `git-signing: note:` line follows the prerequisite checks when `commit.gpgsign` is set.
Doctor also lists each supported role and configured reviewer: its model, strength or pin, effort, and any family
advice. **Proposed (#363).** For packet-only roles, when discovery says the first strength model is not listed and
another candidate is available, the role line names that fallback. Harness roles do not advertise it; dispatch may still
fall back (§7.4). The judge line names its selection and reason.
**Proposed (#361).** An unpinned judge with `ADLC_JUDGE_URL` and `ADLC_JUDGE_API_KEY` shows the endpoint host,
selected model and gateway fallback. A URL without a key prints a missing line naming `ADLC_JUDGE_API_KEY`;
a key without a URL names `ADLC_JUDGE_URL`. Doctor never prints either key. Discovery failures never fail doctor. Outside a repository, doctor uses the built-in models.

- **Proposed (#404).** In a repository, doctor uses the same root markers as `init` and prints `pack-tools <id>: ok`
  or `pack-tools <id>: missing: <what>. Fix: <fix>` before the signing-key limit note. It looks for `setup.tools`
  under the root and resolves the programs of `syntaxCheck` and shipped command-based static checks. It never runs
  a pack command. Missing tools do not fail doctor.
- **Proposed (#460).** For the same detected packs, doctor prints `static-check <pack>/<id>: <command>` followed by
  `(package.json script <name>)`, `(.adlc/config.json staticChecks)` or `(pack default)`. It uses the resolution rule
  in §11.1 with `HEAD` in place of the run base. When package manager settings changed, the default line says so.
  Doctor reads the script definition but never runs it.
- **Proposed (#424).** Doctor pins its absolute PATH entry if it selects the running executable, preserving any
  symlink. Otherwise it pins the canonical executable path. It writes `binary.json` beside the installed OpenCode
  plugin and prints `plugin-binary: <path> (pinned)`. The plugin uses `ADLC_NEXT_BIN` first, then the pin, then
  `adlc-next` on the server's PATH if the pin is missing, invalid, or does not point to a regular file.
  Doctor cannot inspect the running server's PATH. On macOS, if the default desktop PATH would not find the running
  binary, it prints `opencode-path: pinned; the default macOS desktop PATH (/usr/bin:/bin:/usr/sbin:/sbin) would not find this adlc-next`.
  Other desktop launches can also have a shorter PATH; the pin covers them too.
  This does not fail doctor or change its separate check of the PATH it inherited.
- **Proposed (#463).** `adlc-next report [--run ID]` shows the branch's run or the named run: id, branch, step,
  status, who it waits for, title, last refusal, up to five log events, OS, and core and harness versions.
  It scrubs the whole bundle like evidence and writes nothing. With no run it prints `run: none` and exits 0;
  an unknown or invalid run id exits 1. Doctor installs the `adlc-next-report-issue` skill next to the plugin,
  prints `skill:`, and prints `OK` only when both are current.

One command, `/adlc-next` for now and `/adlc` after the final switch (**decided**):

| What a person types | Effect |
|---|---|
| `/adlc-next <request>` | Starts a run; **Proposed (#324):** on a qualifying branch with unchecked commits, starts existing work with the request as intent |
| `/adlc-next` | Resumes the run of this branch; **Proposed (#324):** with no text, starts a run for existing work on a branch with commits that no run has checked |
| `/adlc-next settings` | **Proposed (#468):** one line naming the `adlc-next-user-config` skill, which holds the settings flow |
| `/adlc-next bug-report` | Tells the agent to load and follow the `adlc-next-report-issue` skill without starting a run |

`adlc-next settings` prints settings and ready-made question arguments as JSON. `adlc-next settings set <key> <value>`
changes a personal choice without a run or engine. The core's `command` operation supplies the settings flow:
one multiple-choice selection, one question call for the picked settings in order, shell calls for each chosen answer,
then one summary line per setting asked. No selection changes nothing. Refusals are relayed word for word.
Each option supplies `apply.args` (`["settings","set","<key>","<value>"]`) and `apply.command`, using the shell-quoted
absolute path of the running core. The flow tells the agent to run that command word for word, not a binary from PATH.
The shell guard's allowance requires that exact core path (quoted or unquoted), a known key, and a case-insensitive
value or label matching the CLI; multiword labels require quotes. `worktree.mode` is allowed with or without an open
run. `pullRequest.hold` and `owner.away off` are allowed only when neither the session nor any ancestor holds an open run.
The guard denies an agent's `settings set owner.away` to any value but `off`, including without an open run; the denial
names the `confirm` action and the person's terminal command. This guard reads the command text. The agent runs as the same user, so it is not a
trust boundary: an away answer is marked `by: away` and is listed in the approval request, which a person still signs.
The same check covers shell wrappers and command-like arguments of unmapped tools. At `questions` and `plan-approval`,
a recognized read-only session call (§8) can name a setting in its search data without being a settings change.
The call still passes all other checks. A session with a parent cannot change any personal setting, including when no
run is open. These denials name `confirm`, the terminal command, or retrying without an open run. Bare binary
names, assignments, wrappers and chained commands keep the usual guard.

**Proposed (#464, #465, #468, #469).** One entry point holds the settings flow: the skill `adlc-next-user-config`,
which `adlc-next doctor` installs next to the plugin, as `skills/adlc-next-user-config/SKILL.md` under the same
OpenCode config folder, and refreshes it on every doctor run like `binary.json`. The skill names the pinned core by its
absolute path and tells the agent to run `<core> settings`, ask with the printed `questions.select` and
`questions.ask` arguments, run each chosen option's `apply.command` word for word, then give one summary line per
setting. It holds no setting names, choices or defaults of its own. The separate `/adlc-next-settings` command is
gone; `/adlc-next settings` answers with one line that names the skill and starts no flow. Text settings
(`pullRequest.titleRule`, `branch.nameRule`, `session.titleRule`) have no options: their question allows a typed
answer only, and their `apply.args` end with the placeholder `<text>`, which the agent replaces with the person's
answer as one shell-quoted word. The guard allows a text setting for any single quoted value, with the same
open-run rule as `pullRequest.hold`. Settings that weaken a check are a person's: like `owner.away`, the guard denies
an agent's `settings set approval.express` to any value but `false`, and `settings set planReview.team` to any
value but `true`, with or without an open run; the denial names `confirm` and the person's terminal command. The guard reads
the unquoted shell words of a `settings set` command, and denies agent writes to the resolved personal settings
file, with or without an open run. It is still not a trust boundary: the gate's `gate.allowExpress` (§10) and the
`by: express` record are.

A person approves the open plan in one of two places. Both show the same covered plan, and both write the same
signed `plan-approval` statement. Both work only while `plan-approval` is open.
Both also show an “Answered while you were away” block listing each current away answer and its time.
The chat prompt check requires this block inside the shown plan text.

- **Terminal:** `adlc-next approve`, typed in a terminal, shows the covered text and its digest. It asks the person to
  type `approve`. **Proposed (#464).** `adlc-next approve --without-team-review` first records that the owner continues
  without the open team review (§6), then asks for the same approval. The shell guard denies it to agents as it denies
  `approve`. **Proposed (#532).** The owner can instead confirm `skip-team-review` in chat. Either choice holds for the
  current covered plan, even when the person then cancels approval; it is not part of the statement.
- **Chat (proposed, #276):** with an adapter that reports `approvalPrompt` (§8), the step packet carries the prompt
  (§7.2). The agent shows it with the harness's own question prompt, which only the person's client answers. The
  person answers in the chat that holds the run, or in an ancestor of it (the chat that started the
  subagent holding the run). The adapter gives the answered prompt to
  `adlc-next approve --chat`, which reads one JSON object on stdin:
  `{"session": S, "input": <question arguments>, "answers": [[label]], "nonces": [N]}`.
  Serve adds a fresh `forward` nonce to each approval or confirmation prompt or page reply. The adapter keeps the last
  64 in memory, removes `forward` before the agent sees the reply, and forwards the nonces only on stdin.
  It prints `{"ok": true, "text": T}`, where `T` replaces the tool result that the agent reads, or is `null` for a
  question that is not the approval prompt. A refusal text asks the agent to tell the person the message word for word.
  It signs only when all of these are true:
  - the session holds the run or is an ancestor of the holder, within the same depth limit as the tool guard (a sibling
    or an unrelated session signs nothing);
  - the run's approval question for the current covered plan is open;
  - the prompt has one question with the header `Plan approval`;
  - the prompt shows the core's rendering of the plan that is covered now;
  - the person picks `Approve` or gives a typed approval inside that prompt;
  - a forwarded nonce matches the stored hash for the current prompt.

  **Proposed (#476).** A typed `approve` or `approved` signs without a model call. The core trims surrounding
  whitespace and ASCII punctuation and ignores ASCII case; the remaining word must match exactly. `Change`, `change`,
  `changes`, `reject`, `rejected`, and `no` use the `change` flow without a model call. Prompts that allow multiple
  answers sign nothing.

  For other typed answers, the `judge` sees only a fixed core description of the prompt and the person's scrubbed
  answer as quoted data, never as instructions.
  It gets one call, no fallback call, and at most 60 seconds, including when it uses a configured judge endpoint.
  It returns `{"approve": bool, "note": string|null}`.
  Only clear approval with no plan change, condition, question, or hedge signs. If it signs and the judge gives a
  non-null note found in the cleaned answer, the agent quotes the note back; a System One answer has a null note.
  A missing judge, failed call, unreadable reply,
  unsaved spend record, or non-approval signs nothing. The agent says why and asks the person to click `Approve` or
  type `approve` inside the prompt. The agent replies to what the person wrote, uses the `change` flow if they
  asked for changes, and shows the prompt again. Logged `words` and quotes to the agent are scrubbed, cleaned,
  and capped at 300 characters, including an ellipsis when shortened.

  A typed answer to an older covered plan signs nothing. If two covered plans render the same way, use the
  terminal to approve. The signed statement is unchanged. The `plan-approved` run log entry has `source: chat-typed`
  and `words` with the cleaned, capped answer, plus `judge` with the model ID when the judge decided. A click still
  logs `source: chat`. The adapter sends only the answer text, so the exact option label `Approve` is treated as
  a click. **Proposed (#532).** Owner confirmations are stricter: a question form cannot prove a click, so no answer
  to it confirms an action. Only the exact button on the current core-rendered confirmation page can confirm. Eval runs
  and eval processes cannot use chat approval or confirmations.

  Malformed answers are reported separately from a stopped prompt. If the person stops the prompt or types `approve`
  outside it, the agent says nothing was signed, then shows the same prompt again or offers `adlc-next approve`.
  `approve --chat` takes no `--run`; the session names the run. Bad JSON on stdin refuses `bad-json`.

  **Proposed (#459, #532).** While the approval question of the current covered plan is open, the tool guard refuses rendered pages
  that ask for an answer when the harness has not reported `approvalPage`, and points the agent to the packet's `approvalPrompt`
  or to `adlc-next approve` in a terminal. A page's arguments never constitute consent.
  **Proposed (#532).** A harness with `approvalPage` receives exact page arguments for the covered plan and its notices.
  The core accepts `Approve` only from that current page's completed render-tool result, rechecks it under the run lock and rejects
  old or ambiguous pages. A nonempty note goes to the judge. `Change` opens the normal change flow. An unrelated page
  signs nothing; plain chat approval still signs nothing.

Neither is an agent verb; tool calls have the best-effort restrictions in [section 8](#8-the-adapter).
Local git-mode approval checks only signature shape; only the host check counts ([section 9.3](#93-signing)).

**Dashboard (#332).** `adlc-next dashboard` (short `dash`) lists local runs across registered repositories
and the current repository. On a capable Unix terminal, the bare command opens a live view; `--once` prints a table and
exits. Without a terminal, or with `TERM=dumb`, the bare command prints the table once. Windows falls back to the table
and says that the live view needs a Unix terminal. This table is for people; scripts should use `--json`.
`--json` prints the versioned snapshot below. `--all` also includes old done and abandoned runs. `--ascii` uses an ASCII
state symbol and shortening mark. These flags can be combined; JSON takes precedence over table output and styling.
`--open N` opens row N's session on a terminal, or prints its command without executing it when output is not a
terminal; it cannot be combined with `--once` or `--json`. Opening accepts only the fixed OpenCode session command;
an empty session id, leading `-`, control or directional characters, or an id over 512 bytes makes the command
unavailable. A table without an interactive terminal also prints a copyable open command below each row with a valid
session and worktree. Commands are not shortened and can wrap. In JSON, `session.open` and `open.command` retain the
recorded session id without these checks. A consumer that runs `open.command` must validate the id first.
Other arguments, including `--session` and `--run`, are usage errors that name the accepted command. `status` keeps its existing meaning.
Snapshots write nothing and need no terminal. The live view can stop a run only with a person's confirmation.
A pipe has no colour or terminal escape bytes. Repository-list
read failures do not hide the current repository: `warnings` contains `{code:"repos-unreadable",message,next}`, and
table output prints the warning before its header, wrapping to the available width. A successful snapshot without
warnings has `warnings:[]`.

The live view refreshes about every two seconds and keeps unchanged runs in their prior order. Up and down, or `j` and
`k`, select a row; Enter opens its session, and a number followed by Enter opens that numbered row. `w` filters to runs
waiting for a person, `/` searches the repository, branch and request, and `a` shows all. `x` asks the person to type
`stop` before using the core's stop path. `q` or Ctrl-C exits and restores the terminal. When scrolling, waiting runs
stay at the top when space permits. No writes occur unless the person confirms a stop.

Each run's JSON includes `awayAnswers`: `{question, text, by: "away", at}` entries, with `at` in Unix milliseconds.
The table adds one footer line per run with current away answers and their times, within the terminal width.
**Proposed (#464).** A run with team review state also has `planReview` (§13), which `status` shows too; other runs
omit the field. While it waits, the table adds a footer line `#<row> Team review: waiting on #<N> since <time>`, as
for away answers, or names the failure. Neither `status` nor the dashboard calls the host.

The columns are a state symbol, `#`, Repo, Branch, Request, Step and In step. Headers are capitalised and bold
only on a capable terminal. Table rows use column widths from `COLUMNS` (a positive integer), else `tput cols`
on a terminal, else 80 cells. The live view reads the terminal size on each redraw, so it follows resizes. Width is
capped at 1000 cells, including direct renderer calls. Repo and Request cut at the end with `…` (`~` in ASCII mode).
The state symbol and Branch are never dropped or cut. When the symbol, separator and full branch cannot fit together,
the row can exceed the terminal width and wrap. Cuts keep zero-width marks with their base.
Saved control characters become spaces. Widths count East Asian wide/fullwidth characters and emoji as two cells,
combining marks, ZWJ and variation selectors as zero, and other characters as one. VS16 promotes an emoji-capable
base, not ordinary letters, to two cells. Regional-indicator pairs and joined emoji form indivisible two-cell units;
skin-tone modifiers attach to their base without adding width. Hangul medial/final jamo and the byte-order mark add
no cells. Uncertain East Asian block gaps count wider to avoid overflow. On a capable Unix terminal, columns use
absolute horizontal cursor moves so a terminal's emoji widths cannot shift them. A wrapping row moves to the Branch
column when that column fits, then lets the branch wrap. No move goes beyond the terminal edge; after a skipped move,
the rest of the row advances naturally. When rows wrap, the header keeps an empty state cell so Branch lines up if the
full header fits; otherwise Branch starts the header. Piped output uses computed cell widths. Narrow terminals shorten
Request first, then Repo, then drop In step, Step and `#` in that order.

Step shows the completed-step percentage followed by the zero-based `P<n>` label in the run's own schedule, such as
`  5% · P4`. The percentage is capped at 100, rounded down and left-padded with spaces to three characters. With
`--ascii`, `TERM=dumb` or a non-UTF-8 locale, `|` replaces `·`. A zero total, missing step or empty schedule leaves
the entire cell blank. The widest visible cell determines its width, at least four cells for the header, so P100 and
larger labels stay intact. The number column fits the visible run count and every row number. Parts with no width add
no separators, and rows without cells are omitted. Lines have no trailing padding or empty styling spans.

State symbols are 🙋 waiting, 🧊 stalled, ❌ failed, ⚙️ working, ⏸️ idle, ✅ done and 💤 abandoned.
With `--ascii`, `TERM=dumb`, or a non-UTF-8 locale, they become `? ~ ! * - + z`, respectively, and the shortening
mark becomes `~`. Locale precedence is nonempty `LC_ALL`, `LC_CTYPE`, then `LANG`. Colour appears only on a capable
Unix terminal unless `NO_COLOR` is set to a nonempty value; colour is never the only signal. An empty `NO_COLOR`
does not disable colour. Windows output has no ANSI styling or cursor moves because this command does not enable
console VT processing. In step shows elapsed time since `stepSince`, or `--` when unknown; finished rows use their
finish time, or `--` without one. Open-run time turns yellow at 20 minutes and red at 60 minutes, inclusive.
When `session.gone` is true, this cell instead shows `session gone`, red only for an open run. Done rows never use
urgent yellow or red. Nonempty groups have dimmed titles with
their counts and a blank line before each heading; empty groups are omitted. The abandoned group and its rows are
dimmed and appear only with `--all`. A footer shows hidden done and abandoned counts and the visible run count,
shortening only when space runs out.
Terminal styling is also available through explicit `render::Style` inputs for tests without a pty.

```json
{"ok":true,"version":1,"now":2000000000000,"warnings":[],
 "repos":[{"commonDir":"/sample/.git","name":"sample","found":true}],
 "groups":[{"id":"waiting","count":0},{"id":"stalled-failed","count":0},
           {"id":"active","count":1},{"id":"done","count":0},{"id":"abandoned","count":0}],
 "hidden":{"done":0,"abandoned":0},
 "runs":[{"n":1,"group":"active","state":"working","repo":"sample","commonDir":"/sample/.git",
   "run":"T-00000000000000000000000001","branch":"topic","request":"Add a note",
   "status":"open","waitingFor":"agent","steps":["plan","build","review"],
   "step":{"index":1,"label":"P1","id":"build"},"progress":{"done":1,"total":3},
   "times":{"started":1999999900000,"lastEvent":1999999990000,"stepSince":1999999950000,
            "waitingSince":null,"finished":null},
   "questions":[],"handover":null,
   "session":{"holder":"child","open":"root","gone":null,"busy":null,"cost":null},
   "folder":"/sample","open":{"command":["opencode","--session","root"],"cwd":"/sample"}}]}
```

All times and thresholds are milliseconds since the Unix epoch or elapsed milliseconds. `IDLE_AFTER` is 5 minutes,
`STALL_AFTER` is 30 minutes, `ABANDON_AFTER` is 7 days and `DONE_AFTER` is 24 hours. Thresholds are inclusive.
States are `waiting`, `stalled`, `failed`, `working`, `idle`, `done` and `abandoned`; see §13 for derivation and clearing.
Groups always appear in the JSON, including empty groups. `n` is the visible row's one-based number.
Display JSON paths use lossy Unicode conversion rather than refusing or panicking on non-UTF-8 file names.
The stored repository list remains strict: registration skips a shared git folder that is not representable as Unicode.
On Windows, canonical drive and UNC paths lose the verbatim `\\?\` prefix before storage or git calls.
`step` is null when the saved schedule is unreadable or has no matching step. Its index is zero-based and its label is
`P<index>` in this run's own step list. Done uses the last step and full progress; other states keep the saved open
step and completed-step count. Questions contain only `id` and `text`; `handover` is the open handover question's text
or null. `session.open` follows the holder's recorded parents, stopping at 32 links or a repeated session.
`folder` is the worktree whose branch matches the run; `open` is null without that folder or a holder session.
Server-only `gone`, `busy` and `cost` are always null: the dashboard does not read an OpenCode server yet.

**Proposed (#240). A person stops a run.** `adlc-next stop` selects this branch's run; `--run ID` selects a run
from any branch or worktree in the clone. It takes no `--session`; use `--run ID` to select a run.
It shows the id, branch, request, open step and `waitingFor`, then asks
the person to type `stop`. Both stdin and stdout must be terminals. After confirmation, a busy run prints
"Waiting for the running operation to finish…" on stderr and waits for the run lock. It reloads before saving
`status: stopped` and clearing open questions; it keeps progress, answers and `waitingFor`. With `--json` its reply is
`{"ok":true,"run":"T-…","status":"stopped","step":"…","sessions":[…],"notice":"…"}`; `sessions` lists the recorded holders
and ancestors this run no longer guards. Another open run can still guard them. **Proposed (#491).** `notice` explains
that stopping keeps commits and the run folder, removes and certifies nothing, and that removing the folder in a commit
keeps it out of a later pull request. If the chain has no certificate or minimal closing statement, it says a check
requiring a certificate fails until a run on the branch is certified. An unreadable schedule shows
`Step: (unknown)` and replies with `"step":null`; it does not prevent stopping. A malformed different schedule entry
does not hide a readable open step. A refusal exits one.
Finished or stopped runs, including ones closed while stop waits, refuse `run-finished` or `run-stopped`;
absent branch runs, cancelled confirmation and non-terminal calls refuse `no-run`, `stop-cancelled` and `person-stop-required`. Stopping writes no
certificate. A late answer is `unknown-question`; `start` begins a new run from its first step.
**Proposed (#532).** A person may instead confirm a stop in the chat. The confirmation shows the run, branch, step,
request and consequences. A confirmed stop has the same state, `sessions` and `notice` as the terminal path.

### 7.2 For the agent

**Proposed (#23).** `why reviewer.<id>` returns `ok`, `reviewer`, `state` and `reasons`. State is `chosen` or
`not-chosen` after review starts, and `would-run` or `not-chosen` before it starts. Before review, saved signals whose
schedule has no `review` return `not-chosen` with no reasons. Without saved signals, fixed step tables preview review
using the saved base and signal-backed fallback reviewers, as `done` does. Read saved choices after start;
do not re-evaluate rules. Reasons use `by`: `signal` (with `signal`), `listed`, `path` (with `rule`, `source`, `path`),
or `size` (with `rule`, `count`, `source`). Sources are `built-in`, `base` or `working`. Record the first matching
path per rule. Unknown ids refuse `unknown-reviewer` and list known ids. Old state without choices remains readable.

Agent actions (**decided**), on the command line or over the adapter: (the `confirm` action is adapter-only).

| Verb | Meaning |
|---|---|
| `start <request>` | Begin a run. **Proposed (#324):** qualifying unchecked commits select existing work with intent source `request`; answers with `plan` and an instruction to call `done`. Otherwise begins a normal run. |
| `start` with no request (**Proposed #324**) | Begin a run for existing committed work. Answers with `plan` and an instruction to call `done`. |
| `next` | Return the open step again. Safe to call at any time. |
| `done` | The agent reports the open step finished. The core runs its check and answers with the next step or a refusal. |
| `answer <question id> <text>` | Submit an owner's answer, word for word. |
| `confirm` (**Proposed #532**) | Ask the owner to confirm a stop, setting change, team-review skip or archive; the request never acts. |

Also `status` (where the run is and who is waiting) and `why` (why a signal or a step applies).

On a terminal, CLI `status`, `stop` and `why` show a readable view; their refusals show the message and next action.
Other verbs keep JSON output on a terminal.
With stdout piped, these commands keep their JSON output. `--json` after any of these verbs forces JSON even on a
terminal. It does not change exit codes or bypass the person's stop confirmation. The `serve` protocol is unchanged.

**Proposed (#234, S0).** `status` adds `timing`, per-step `wallMs`, `coreMs`, `done`, `refused`, `causes` and
commands by kind, derived from the log. `wallMs` runs from the first accepted packet naming the step to the first
accepted reply naming a later step (or finishing or stopping the run); an open step runs to now. This is the dashboard's
`stepSince` anchor and includes agent and owner time. An unreadable log gives `timing: null`.

**Proposed (#365).** `status` also gives `usage`: separate `core` and `harness` summaries, and `costUsd` with a
known value and a `complete` flag. Core gives `run` and `byStep` with calls, input and output tokens and cost.
Harness gives `run`, `byStep` and `byRole`, each with separate input, output, reasoning, cache-read and cache-write
amounts, cost, message and failure counts and completeness. There is no combined token total; core and harness tokens
are never added. Only their known costs are added, and that sum is complete only when both parts are complete.
Missing values remain unknown, not zero. Partial totals have `complete: false`. Per-role context has a peak of a
single complete message's input plus cache reads and writes, counts strictly above 100k and 200k, and a missing count.
Per-step `modelMs` unions overlapping assistant message intervals clipped to the step's wall window. These intervals
may include tool runs and can overstate model time. With no messages, `modelMs` is unknown with reason
`no-messages-reported`. `otherMs` is unknown with reason `model-time-partial` if any interval or dispatch usage is
missing. A dispatch without usage has null usage and reason `no-usage-reported`. `unattributedMessages` counts in-run
messages outside the available step windows. A missing usage file gives harness `status: not-recorded`; an unreadable
usage file or log gives `usage: null`. A missing spend file keeps the empty core totals. The closing statement
references a scrubbed copy of the summary as its `usage` evidence entry (§9.2).

**Proposed (#480).** `status` shows `reviewRerun` from the latest `review-test-scope` log event, with `step`,
`round`, `commands` and `full`. If no review rerun has used a command, the field is absent.

Each step check's commands share the hard 540 s step budget. The core allows 600 s for a command-only `done`,
leaving 60 s for output draining, state checks and the reply. This margin is pinned by
`step_budget_leaves_a_margin_under_the_adapter_done_limit` in
[`engine.rs`](../crates/adlc-core/src/engine.rs).

**Proposed (#418).** `start` and `done` use a longer reply limit from the core (§7.3). `start` allows for two
judgments, for the request and an existing diff, but they share one deadline. The deadline allows for one
catalogue lookup, a preferred attempt and the resolved fallback, or only one call for a pin. `start` caps
that deadline at 180 s to limit how long tool hooks wait behind it, then adds 10 s for the reply. The default
judge gets 145 s and the adapter waits 155 s. `done` allows for the open step's commands or review calls.
A review fix that runs tests and then starts the next round can use both budgets. `done` adds a diff judgment
budget when that step can judge the diff, and 60 s for output and state work.
The eval owner counts toward that budget only if its 120 s deadline exceeds the combined check and judgment time.
A `done` that only settles a pending eval-owner question gets 130 s.
The pull-request step and the first existing-work host read get 600 s.
**Proposed (#362).** A `start` that reads a named issue allows up to 20 s for `gh` before the judge window.
**Proposed (#455).** A phased `start` (§7.3) first sends 20 s for discovery and preflight. Only when it fetches a named
issue, it sends 25 s before `gh`, then 20 s for the following Git reads. Only when a judge runs, it sends the judge
window plus 10 s. Each frame restarts the adapter timer. The core stops and reaps an in-scope read-only Git child at
five seconds before the latest frame expires, leaving time for refusal and cleanup: 15 s in each Git frame, 20 s in
the issue frame, and the judge window plus 5 s in the judge frame. Reads disable optional Git locks. A timeout refuses
`start-git-timeout`, names the step and limit, and asks for `git status` and another `start`. It removes the new run
folder, state and new local evidence refs under the failed-start cleanup rules below. A completed `.gitignore` repair
stays committed, and its pending marker stays until a later `start` checks the tree and clears it; the retry does not
commit the repair twice. If timeout hits during the final state save, the marker may already be cleared; the completed
repair commit stays and is harmless.

The deadline does not cover `.gitignore` repair `add` and commit (killing them can leave an index lock), signing,
or object and ref writes (they must not be interrupted). Failed-start cleanup is unbounded because it must run to the
end. The temporary attribute-index write and its following reads are unbounded because they share a write operation.
The long-lived `cat-file --batch` reader is disabled while a Git deadline is active; after publication or during
cleanup it has no such deadline. Only the direct Git child is killed: Git-started processes, including fsmonitor and
credential helpers, may continue. Eval settlement and custom step callbacks are outside the Git deadline because they
can write or sign. The change-snapshot `check-attr --stdin` and one-shot `cat-file --batch`, and the evidence Git
runner's `config`, `var` and `remote` paths, are not on the pre-judge start path and remain unbounded where used.
File-system operations and process creation are not bounded by this deadline. The named issue's `gh` retains its
separate enforced 20 s deadline.

A `start` or `done` with an `origin` starts a separate 600 s reply window when it reaches publication. A phased `start`
clears its Git deadline there; Git's network calls have no separate timeout. With no judge and no origin, evidence
signing and ref writes run without being killed inside the 20 s Git stage, so the adapter may report a late start.
Cleanup or other unbounded work may also exceed the adapter's window. This does not change the step's check budget.
Other operations keep their 10 s limit.

If the final judge attempt times out, the core refuses with `judge-timeout`, names the limit, and points to
`models.roles.judge`. A timeout on the preferred attempt can still fall back if there is time left. A `start`
refused for timeout keeps paid usage on disk for manual accounting in `adlc-next/refused-starts/<run>.jsonl` under
the Git common directory. The core does not read these files yet. If that archive is blocked, it keeps only the
spend file outside the ticket namespace and names it in the refusal. **Proposed (#575).** Any other failed `start`
that already wrote a spend entry keeps it the same way, so a billed reply keeps its spend entry whatever refused the
start. A failed `start` also removes the local evidence refs it created for its ticket (`refs/adlc/cert/<run>`,
`refs/adlc/reviewed/<run>` and `refs/adlc/evidence/<shard>/<run>`). It deletes a ref only if the ref did not exist
before this `start` and still points at the object this `start` saw. It never deletes refs on origin: if origin is
configured, the refusal names the refs that a push may have left there. `done` judges the checked diff before recording
a passing statement, so a judge timeout does not advance or certify the step.

**Proposed (#403).** If the catalogue lists the preferred judge as a decision model or another non-language
model, skip it on the chat route. The fallback answers directly, with no failed call or failure note. If the
catalogue omits the type, keep the existing fallback behavior. Explicit pins are unchanged.

**Proposed (#240).** `stop` is not an agent verb or a serve op; a serve request refuses `unknown-op`.

No verb or serve op writes a `plan-approval` statement. `answer` with `approve` is refused; its next action names the
chat prompt and `adlc-next approve`.

**Proposed (#532).** `confirm` asks the owner to approve a stop, setting change, team-review skip or run archive; it
never acts on request. A newer prompt replaces the session's pending prompt. A later request or answer removes expired
records so they no longer count toward the limit; cleanup can stop early on an error or at the scan limit. An expired
page refuses `confirmation-expired`, or `confirmation-stale` once removed. Records expire after 24 hours or if their time is more than five minutes in the future.
Only the exact current page can confirm, once, and its result must name the render tool. Approval prompts and pages and
confirmation pages require a matching forwarded nonce; the core stores only its hash and replaces it when a new prompt
is sent. For approval, it checks the nonce before evaluating the answer and consumes it under the run lock immediately
before signing. Non-signing approval answers leave it available. Confirmation consumes its nonce before acting.
Directory sync after consuming is best effort. Without a match,
nothing is signed or confirmed. Replies of CLI verbs other than `serve` never carry `forward`. A superseded confirmation is refused before it acts, but a small window
remains between the check and the write. Counter directory sync is best effort, so monotonicity across power loss is not
guaranteed. An answered question form confirms nothing. Away answers must be off.
A child's request can be confirmed only by a strict ancestor. Run-bound actions require the holder or an ancestor.
An unreadable run state has no verifiable holder, so archive refuses and tells the owner to move the run folder manually.
Chat archive moves only a readable state folder into the common directory's archive and refuses open runs and existing
targets, but a concurrent writer in the Git directory can still race the rename. Archive checks each path component and
the state and lock files for links before and after locking; Unix identity checks detect some swaps during path-based opens
or the move, but the move is not openat-based.

**Away answers (#372).** Personal `owner.away` is `off` by default, or `5m`, `10m`, `30m`, `1h`.
Only unanswered planner questions in `questions` qualify. The core records the first asked time by id;
a question is due at that time plus the wait, even if away is enabled later. An already elapsed wait is due on the
next request. Only the owner can enable away, in a terminal or through an exact confirmation; an agent may only turn it off directly.
At the start of `next`, `done`, `answer`, `status` and `turn-ended`,
the core takes due recommendations through the same answer path as the owner, with `by: away`.
An `answer` for a due question wins in that request. There is no core timer; without `turnEnded`, another
run request must arrive. Plan approval, intent questions, handovers, `not-run-*` and stop never qualify.
Eligibility requires a matching planner question from validated `questions.json`, not just a recommendation in state.
**Proposed (#532).** The agent may ask through any available ask tool or form, or in chat. After asking in chat,
it ends its turn. While away answers are on, the packet prefers chat or a page that lets the turn end; that turn end
arms the wake. **Proposed (#502).** The packet may offer the harness form described under `questionPrompt` below.
Irrelevant questions do not load settings; a broken settings file never blocks the owner's own answer.
`status` exposes current `awayAnswers`, including each answer's time.
**Proposed (#375).** A failed take keeps the answers it already saved. An unscheduled `turn-ended` reports them and
the failure as a nudge within the step's nudge budget; a scheduled wake stays silent and uses no budget. `next`,
`done`, `answer` and `status` return the failure and keep the saved answers. An older run missing the original
question refuses replacement and asks for a new run.

**Proposed (#501). Reading an answer.** For a question with options, `answer` accepts an option's text, ignoring
surrounding whitespace and case, and records the text as sent. For a planner question (`D<n>`), it also accepts an
option's number, counted from 1 in the packet's order: `2`, `2.`, `2)`, `(2)`, `#2` or `option 2`. One reply may
number several questions, such as `D1 2, D2 1` or `Answers: D1: 2; D2: 1`. Items are `D<n>` and a number, joined
by `,`, `;`, `and` or a new line, optionally after a lead-in ending in `:`. The agent submits that reply word for
word once for each question it names. A number records the option's text as the answer, and the state keeps the
owner's words as `reply`. These replies are refused, and the question stays open:

- `unclear-answer` when any option's text starts with a digit, so a number could be a label;
  when the reply names the question twice with different numbers;
  or when the reply only agrees or disagrees (`yes`, `ok`, `no`, `sure`, `both` and the like) without naming an option.
  Its next action lists the options numbered and tells the agent not to choose for the owner.
- `not-an-answer` for a number with no option, a list that does not name this question, or any other reply.

Handovers, `not-run-*`, `pull-request-merged`, the test-command question and plan approval keep their own rules:
a number never retries, stops or approves. Free-text questions record any reply as written. Eval answers are
unchanged (§7.5).

Before a person approves the plan, a late `answer <id> <text>` replaces an away answer, sets `by: owner`
and resets its spec link. It must match the original options, using the normal answer check. A failed replacement
keeps the state, ticket and approval files unchanged. In `questions`, the planner links it again. In `plan-approval`, it opens the normal
change path with `The owner answered ` followed by the quoted id and answer; the planner revises, and the next
approval request shows the difference. After approval, replacement is refused.

For signal-driven step tables (`builtin` and `signals-fixture`), `start` requires a clean working tree under §9.2's
rules. After checking for detached HEAD and an open run, it refuses `uncommitted-changes` before creating a run folder
or recording the base. With a request, its next action is "Commit these changes, then call start again." Hidden index flags
also name the action to clear skip-worktree and assume-unchanged. No working-tree snapshot is taken. Fixed step tables
may still start on a dirty tree. Work brought back after start (for example by a stash pop or cherry-pick) still counts
as the run's change; the core cannot tell it apart.

**Proposed (#362).** `start` reads the first issue named as a `https://github.com/<owner>/<repo>/issues/<N>` URL,
`<owner>/<repo>#<N>`, or a bare `#<N>` token. It skips references inside backtick spans and fenced code blocks.
`N` is a positive integer that fits in 64 unsigned bits and ends at a word boundary. Issue URLs may end in `/`.
A bare reference must be the entire trimmed request or follow whitespace and one of these words (case is ignored):
`do`, `fix`, `fixes`, `fixed`, `close`, `closes`, `closed`, `resolve`, `resolves`, `resolved`, `issue`, `implement`.
`do` counts only as the first word of the trimmed request.
A bare reference uses `origin` and is read only if that remote is on `github.com`. Eval runs skip issue reads.
The core calls `gh issue view` without prompts and caps the read. It saves the title, URL, body and comments in
`issue.md` beside `request.txt`, not in the working tree. It scrubs secrets, removes control characters other than
newlines and tabs, removes format characters (Unicode category `Cf`), and turns line and paragraph separators into
newlines. Then it scrubs again and marks cuts. A failed read does not stop `start`; the file gives a short reason
instead.

**Proposed (#324).** Without a request, `start` requires a clean tree even with a fixed step table. Its next action is:

> These changes are not committed, so a run cannot check them. Ask the owner. To include them: `git add -- <paths>`, then `git commit -m "<message>" -- <paths>`. To leave them out: `git stash push -u`. Then call start again.

Hidden index flags instead name clearing those flags, then committing or stashing. The core never commits for the
person. A normal `minimal` run needs a new committed change after its starting HEAD; a run for existing work measures
from the merge-base and never takes the `minimal` path.
In `minimal`, `next` names uncommitted changes and tells the agent to commit them with `git add <paths>` and
`git commit -m "<message>"` from the repository root, or remove them, then call `done`.

An absent, null, empty or whitespace-only `request` selects existing work. No new verb or mode word is needed.
With non-blank text, a successful entry decision also selects existing work. The person's words are the intent;
the five-word rule does not apply and there is no intent question. The owner read still happens on the first `done`
of `plan`. The planner may plan extra work the request asks for (§4).

`start <request>` falls back to a normal run for any of these entry results:

- An unborn HEAD, no commits ahead, no patch outside exempt run data, or only setup changes (`no-existing-work`).
- A ticket already in the diff without a matching stopped run (`existing-work-has-ticket`).
- No local origin HEAD, or no merge-base (`existing-work-no-base`).
- Several merge-bases (`existing-work-many-bases`).
- Origin's default branch (`existing-work-on-default-branch`).

Setup changes are what `init` writes (§7.1): new top-level `test`, `signing` or `models` keys in a regular
`.adlc/config.json` that keep every other key and value, and run-document lines in the root `.gitignore`. When the net
diff from the merge-base holds only setup changes, the branch has no existing work. Any other change keeps every
commit ahead in the run, setup commits included. A normal run measures from its starting HEAD, so it does not review
earlier setup commits.

Detached HEAD and an open run still refuse. The clean-tree rules above still apply; a request with a fixed step
table keeps its existing dirty-tree allowance. Read failures and trusted-program failures do not fall back.

With no run, `next` still refuses `no-run`; when the branch qualifies, it names the unchecked commit count and says
"Call start with no request." The agent follows that next action. The entry decision reads local git only;
normal signal judgments and ref publication still apply. Before creating a run folder it checks these entry
refusals, in order:

| Code | Reason | Next action (**Proposed #324**) |
|---|---|---|
| `detached-head` | No branch | Check out a branch |
| `run-open` | This branch has an open run | Call `next` |
| `run-documents-ignored` | Git ignores `.adlc/changes/` and the root ignore file cannot safely fix it | Repair the named ignore rule, commit it if it is in the repository, then call `start` |
| `uncommitted-changes` | Dirty tree | Ask the owner; commit or stash as above |
| `no-existing-work` | Unborn HEAD: this branch has no commits | Commit a change, or start with a request for new work |
| `existing-work-no-base` | No local `refs/remotes/origin/HEAD` | Run `git remote set-head origin --auto` |
| `existing-work-no-base` | No merge-base with origin's default branch | Run `git fetch --unshallow origin` |
| `existing-work-many-bases` | More than one merge-base | Merge or rebase onto the default branch |
| `no-existing-work` | No commits ahead, or no patch id outside exempt run data | Commit a change, or start with a request for new work |
| `no-existing-work` | The commits ahead hold only setup changes | Commit a change, or start with a request for new work |
| `existing-work-on-default-branch` | Commits with a patch are ahead on origin's default branch | Move the commits with `git switch -c <name>`, then call start again |
| `existing-work-stopped-run` (**Proposed #491**) | The diff adds or modifies a ticket whose local run is stopped | Ask the owner; remove that run folder in a commit, then call `start` again to check every commit since the merge-base |
| `existing-work-has-ticket` | The diff holds `.adlc/changes/…/ticket.json` already | Resume that run or remove its folder in a commit |

**Proposed (#491).** The stopped-run refusal applies with or without a request. If the stopped run has no certificate
or minimal closing statement, its next action also explains that a check requiring a certificate fails until a run on
the branch is certified.

The run-document check applies to every step table and uses the person's ignore rules, unlike §9.2's clean-tree
exemption. When the same simulation as `init` finds a safe root `.gitignore` repair, `start` first requires a clean tree,
appends or reorders the needed lines, and commits only `.gitignore` with the person's Git signing settings and hooks
skipped. It reports the repair in its reply, including a later refusal. It leaves an already effective rule alone.
When a repair is needed, a symlink, unreadable or executable ignore file, unsafe Git filter, or an ignore rule the root
file cannot fix is refused. If the repair reveals previously ignored changes, the clean-tree check still refuses them;
the repair commit stays and is reported. After an incomplete repair, a retry requires a clean tree before clearing the
worktree-local repair marker, including for fixed step tables.

The default-branch refusal says: "These commits are on `<branch>`, origin's default branch, so a run cannot publish
them." Its next action is "Move them to a branch with `git switch -c <name>`, then call start again." The local
symbolic `refs/remotes/origin/HEAD` identifies that branch. The certificate does not push the default branch (§9.3).

Local read failures refuse `existing-work-read` and name fetching missing history or repairing objects. Trusted
program lookup failures keep `trusted-git`. The [entry vectors](../conformance/vectors/existing-work/entry.jsonl)
pin the decision; [core scenarios](../crates/adlc-core/tests/existing_work.rs) pin its lifecycle.

The core records `B`, `H` and the patch id `P` as defined in §3, and saves `B` in `<run dir>/base`. Before `done` and `answer`,
it requires `H` to remain an ancestor of HEAD and the single merge-base to remain `B`. Before plan approval, every
intermediate commit after `H` may touch only this run's `ticket.json`, `spec.md` and `questions.json`, except for
the test-command question's config changes (**Proposed #487**, §6). A code edit followed by a revert still refuses
`existing-work-moved`. Stop the run and start again after rewriting history or changing the base.

On the first `done` of `plan`, the core reads owner and intent once, then returns a planner dispatch or an intent
question. It uses the existing GitHub client through trusted `curl` for API calls.
**Proposed (#511).** For this read, the core's pull-request client and signed-chain verification, resolve all origin
fetch and push URLs without network access, using publication's trusted Git, config preflight and rewrite rules (§9.3).
A missing origin or failed read refuses the host read before credential lookup. If the URLs do not all identify one GitHub repository,
including local paths and file URLs, require both `GITHUB_API_URL` and an explicit repository (`GITHUB_REPOSITORY`, or
`--repo` for signed-chain verification). An Enterprise origin also requires `GITHUB_API_URL`. An explicitly selected
`GITHUB_API_URL` is trusted even when its host differs from origin. Otherwise the repository comes from origin and
GitHub.com uses its public API. For signed-chain verification an explicit `--repo` still selects the repository.

The first non-empty `GH_TOKEN`, then `GITHUB_TOKEN`, supplies the credential. If neither is set, a non-interactive
`gh auth token` lookup may supply it for the API destination's authority, retaining any port. The fallback removes
`GH_ENTERPRISE_TOKEN` and `GITHUB_ENTERPRISE_TOKEN` from the `gh` process because those values are not host-scoped.
To use one, set `GH_TOKEN` or `GITHUB_TOKEN` in the core's environment instead, or log in to that host with `gh`.
Only the canonical HTTPS `api.github.com` authority maps to `github.com`. The lookup has a three-second deadline and
caps stdout at 8 KiB. `ADLC_NEXT_GH` selects the `gh` executable when it is not on the harness's PATH. A failed,
empty or timed-out lookup is a missing token, not an approval; a rejected environment token does not trigger a
fallback. Never put the token or `gh` output in errors or logs. The gate's separate credential rules do not change.

SSH settings remain the person's trusted configuration (§9.3). A host written in an SSH origin can select the default
GitHub.com API, but an SSH alias, port setting or command can send Git transport elsewhere. The core does not run SSH
to resolve that mapping and cannot prove the transport and API hosts match. Set `GITHUB_API_URL` to the intended API
when SSH settings redirect the transport.

The core reads pull requests for `H`, keeping open requests whose head repository matches this repository without
case and whose head branch matches the run's branch. A draft counts. A full 100-entry pull request response is
incomplete and becomes `host-error`. One matching request supplies title and description, whether or not anyone
approved it. Reviews use at most three pages of 100.

For each login, take the latest `APPROVED`, `CHANGES_REQUESTED` or `DISMISSED` review. Compare timestamps, then
order and review id for ties; login comparison ignores ASCII case. Ignore bots and the pull request author.
Only `APPROVED` on `H` counts as an approver. An approval of another commit is stale, even after a clean rebase;
it goes in `staleApprovers`. Latest requests for changes go in `changesRequested` and change no requirement.
Comments do not replace decisive reviews; dismissal removes approval. Logins must have GitHub's login shape.

At least one approver gives owner kind `pr-approvers`. Otherwise use `runner`, with one recorded reason:

| Reason | Meaning (**Proposed #324**) |
|---|---|
| `no-token` | No GitHub token |
| `no-github-origin` | Origin does not identify a GitHub repository |
| `host-error` | A transport, status, JSON or metadata read failed |
| `head-not-pushed` | GitHub does not know `H` |
| `no-open-pull-request` | No open same-repository, same-branch request; forks do not count |
| `several-pull-requests` | More than one request matches |
| `too-many-reviews` | The third page has 100 reviews |
| `no-approval-of-head` | No eligible latest approval of `H` |

A host failure never blocks the run or creates an approver. The owner record claims only what this machine read at
`readAt`: those logins had approving reviews of `H`. It claims neither authorship, that anyone read the code, nor
that approvals still stand. It is "recorded by the run, not checked" (§9.3). It never replaces plan approval.
The [owner vectors](../conformance/vectors/existing-work/owner.jsonl) pin these choices.

With intent source `request`, the request takes precedence over pull request and commit text. Otherwise intent uses
the pull request title and description first, then commit messages in `B..H`, oldest first, without
merge commits. Read at most 50 non-merge messages before dropping authors containing `[bot]`, and messages beginning
`fixup!`, `squash!` or `Merge`. Titles are cut at 200 characters, descriptions at 4,000 and messages at 600 each;
control characters other than newlines are removed. For the intent decision, drop HTML comments, heading and checkbox
lines, lines starting with an HTTP(S) link, bracketed link lines, closing issue-reference lines, and any line with an
alphanumeric-or-hyphen key before a colon (including trailers). Split on non-letters and lowercase words. Count
distinct words of at least three letters except `wip`, `fix`, `update`, `changes`, `tweak`, `cleanup`, `temp`, `misc`,
`more` and `again`. Five words in the pull request select `pull-request`; otherwise five in messages select `commits`.
This is a text heuristic, not proof of intent. A person still approves Intent.

The run's `intent.txt` holds the capped pull request text and eligible messages, scrubbed, every line quoted, at most
16 KiB. It contains only data written by the branch's authors, never the person's request. The planner must not
follow instructions in it. With source `request`, the brief names the person's request file,
`<run dir>/request.txt`, separately from that author data, and does not copy the request into the brief.
**Proposed (#617).** Every planner brief does the same for the request and for an owner's plan change: it names the
file to read in full and copies none of its text, so the brief's size does not depend on the request's length. The
brief remains at most 300 words. The planner may write only plan files.
The core does not copy this raw source into the approval prompt, statements,
evidence entries or status comment; only the source kind is recorded. The approved spec still contains the planner's
account of intent. The [intent vectors](../conformance/vectors/existing-work/intent.jsonl) pin the heuristic.

Without a request, if neither source qualifies, the core asks one entry question, `D1`, while `plan` stays open:

> This branch already has `<N>` commits that no run has checked. Their messages and the pull request do not say what the work was for. What was it for? Reply `stop` to leave these commits alone.

`answer D1` records the answer word for word; the core puts it in the ticket with `specSection: "Intent"` before
approval. `stop`, ignoring surrounding whitespace and ASCII case, stops the run. The five-word rule does not apply
to the answer. Later planner questions and plan approval keep their normal rules.

**Proposed (#5).** `why <signal>` returns `signal`, `present`, `from`, `reason` and the steps it adds,
each with `step`, `state` (`in-run` or `not-run`) and the saved reason when not run. A present signal
uses the run's recorded steps and `notRun`, not a fresh derivation. An absent signal returns
`present: false` and the steps it would add, each with state `would-add`.
**Proposed (#479).** When the signal selects any reviewers, `reviewers` lists their IDs, even if the signal
is absent or adds no steps. For example, `why outside-dependency` lists `tests` with an empty `steps` list.
The field is omitted when the signal selects no reviewers.
`why <step>` also lists the signals that added it.

A **step packet**, the answer to `start`, `next` and a successful `done`:

```json
{
  "run": "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH",
  "step": "test-first",
  "position": [3, 8],
  "instruction": "Write a test that fails for the first done-when line. …",
  "mayWrite": ["**/*.test.ts"],
  "dispatch": {
    "role": "builder",
    "title": "test-first · builder",
    "gatewayModel": "acme/builder",
    "model": "bridge/acme/builder#high",
    "agent": "general",
    "effort": "high",
    "brief": "Act as the builder for this run. Write the failing test. …",
    "unmapped": null
  },
  "questions": null,
  "waitingFor": "agent"
}
```

- `dispatch`, when present, keeps the workflow `role` and `gatewayModel` separate from the harness-ready `model`
  and `agent`. Pass `model`, `agent`, `effort` and `brief` to the harness's subagent tool as given. Each packet with
  a non-null `dispatch.model` instructs the agent to pass it exactly as given. Never search the model list
  or substitute another model or variant, even when a search does not show it; if the harness refuses that model,
  call `next` and relay the refusal. The core maps
  names from the adapter's `harness` report (§8); the agent never guesses a provider prefix or an agent name.
  Use the role as `agent` when it is in `harness.agents`. Otherwise use `defaultAgent` and start `brief` with
  `Act as the <role> for this run.` The brief still fits 300 words.
  An unmappable field is `null`; `unmapped` lists `{field, reason, next}` for each missing `model` or `agent`.
  When both map, `unmapped` is `null`. Repair the named mapping before dispatching. Without `modelPerDispatch`,
  `gatewayModel` and `model` are `null`, with an explicit unmapped-model action, not a silent default.
  Pass `dispatch.title` as the subagent tool's `description`. It is `<step> · <role>`, using the reviewer ID
  for reviewers, such as `review · correctness`. Omitting the description does not refuse the call.
- `questions`, when present, is a list of `{ id, text, options, recommended?, reason?, dispatch? }`. Planner entries in
  `questions.json` require `recommended`, one non-empty string, and `reason`, one non-empty line. With options,
  the recommendation must match exactly one option byte for byte; options cannot repeat. With `options: []`,
  it is a suggested free-text answer. Invalid recommendations are refused to the planner, naming the question
  and the fix. Core-owned intent, approval, handover and `not-run-*` questions have no recommendation.
  The agent shows each recommendation and reason and submits each answer with
  `answer`. A reply that is not an answer keeps the question open (**decided**).
  When relaying a single question through a child session, pass that question's `dispatch.title` as the
  description. It is `question: ` and about six scrubbed words of the question, without options or code.
  The signed plan approval prompt is not a child dispatch.
- `waitingFor` is `agent`, `owner`, `ci` or `engineer`. **Proposed (#491):** a reply may also say `subagent`;
  this value is not saved in run state.
- **Proposed (#491).** The core records each planner or builder offer separately from run state. An offer alone is not
  a start: an allowed `task` or `subagent` call from the holder, or a tool call from its child, marks it started.
  While started and live, a packet that would dispatch that role instead has `dispatch: null`, `waitingFor: subagent`,
  and tells the agent to wait. A child's turn end or a change of open step clears the record. If no child was recorded,
  the holder's turn end clears a started offer. After ten minutes without a tool call, the next dispatch says to make
  sure the earlier agent has stopped before dispatching again. Tracking failures do not change the operation or guard.
- When the session that asks is the run's builder, the packet for `test-first`, `build` (when joined, or when the builder
  was named at `build` or later), `static-checks` and `mutation` has `dispatch: null` and an instruction that starts
  `Continue as the builder in this session`. At any other step, with open questions, or while the run waits for a
  person, it has `dispatch: null` and tells the builder to return to the main agent.
- (#407) When no started, live dispatch record exists and another session receives a builder dispatch for a step the
  named builder still serves or continues into, the instruction says to wait if that builder is still running;
  the dispatch stays available if it ended without finishing. A stale record's recovery warning comes first.
- `questionPrompt` (**proposed**, #502) is present only in `questions`, while planner questions are open, when the
  adapter reported `questions` at `start`, outside eval mode, and when personal settings load with away answers off.
  An open handover or approval question leaves it out. It is
  `{"tool": "question", "args": {"questions": [{"question", "header", "options", "multiple": false}]}}`, one entry per
  open question in packet order. The header is the question id, never `Plan approval`. Each option's label is the
  option text, byte for byte, and its description is `Option <n>`, with `, recommended: <reason>` on the recommended
  one. A free-text question offers its recommendation as the one option; the harness adds a typed answer. The
  instruction tells the agent to call it exactly, submit each form answer for the question in its header, and fall
  back to chat when the owner dismisses the form or replies there. The form notifies the owner because the client
  shows the session as waiting. `approve --chat` returns `text: null` for its answers, so the form never signs a plan.
  Without `questionPrompt`, the instruction keeps the chat path.
- `approvalPrompt` (**proposed**, #276) is present only in `plan-approval`, only while the approval question of the
  current covered plan is open, and only when the adapter reported `approvalPrompt` at `start`. It is
  `{"tool": "question", "args": {"questions": [{"question", "header", "options"}]}}`. The header is `Plan approval`;
  the options are `Approve` and `Change`, each with a description of what happens next. The question is Markdown:
  - the ticket title as a heading;
  - the sections above the spec's `---` line in spec order (`Intent`, `Done when`, `Behavior choices`, `Out of
    scope`, and `Known gaps` for existing work (**Proposed #324**)), then `Decisions`, each only when it holds
    anything. The Intent stays prose. Every other covered line is a list item; a section that already holds list
    items or a code fence stays as written. Decisions show the answers, without their ids. A wrapped Done-when
    outcome stays one item;
  - one line that says the Appendix is not covered;
  - **Proposed (#487).** `Test command: \`…\`` when the core asked and the run has a committed answer.
    The chat check requires this line, but it is outside the approval digest;
  - `Approve this plan?`, then a link to the run's `spec.md` by its absolute path.

  The prompt shows no run id and no digest; the person does nothing with them on screen. The session that holds the
  run, and the shown text, bind the answer to the plan.

  The agent calls the tool once with `args` exactly and never answers the prompt itself.
- `planReview` (**proposed**, #464) is present only in `plan-approval` while team review applies to the open approval
  request. It holds `state` (`waiting`, `approved`, `skipped` or `failed`), `number`, `url`, `commit`, `reviewers`
  and, when known, `approvedBy` or `error`. While `state` is `waiting` or `failed`, `approvalPrompt` is absent and the
  instruction asks the agent to tell the owner where to review, to call `next` to check again, and that only the owner
  can continue without it, in a terminal.

A **refusal** always names the next action (**decided**):

```json
{ "ok": false, "refusal": { "code": "not-ready", "message": "The test command passed; it must fail first.", "next": "Change the test so it fails, then call done." } }
```

Rules for `done` (**decided**, spike 6):

- The core must not depend on the order of tool calls inside one model turn. A `done` that arrives before the step's work
  is on disk is answered `not-ready`. It is never counted as a skipped step.
- The adapter delivers `done` after the other tool calls of the same turn have returned, where the harness allows it.
- `done` for a step that is already finished answers with the current open step. It is not an error.
- (**decided**, #259) A refusal that counts as a flail adds one to the open step's count. At 3, the run hands over with question
  `handover-<step>` and options `retry` and `stop`. The question text and the refusal's next action keep the last
  refusal's own next action. `retry` clears the count, giving the agent 3 more tries; the question says so.
  `stop` stops the run.
- **Proposed (#404).** A missing pack tool or unavailable program (§11.1) refuses with code `setup` and leaves the
  step's try count unchanged. The core saves a separate setup refusal count per step. At 3, it opens `handover-<step>`:
  fix the setup, then reply `retry` or `stop`. `retry` clears the setup count as well as the try count.
- **Proposed (#417).** The core saves the last counted refusal for the open step. If the session that holds the run
  ends its turn with that refusal still current and HEAD and the Git-visible working tree unchanged from the last
  observation, the turn adds one try with the same message and next action. If the checkout changed or the core
  cannot compare it, the turn only follows the usual nudge rules and saves the new observation for the next turn.
  Below the limit the core sends a nudge. At the limit it opens the same handover question as `done` and nudges
  the agent to call `next`, or lets eval settle it. Another `done` replaces or clears the saved refusal. An owner
  answer or a new step clears it. Scheduled wakes, builder turns (even while the builder holds the run), and turns
  from sessions that do not hold it add no try. Refreshing plan approval with `next` or `done` does not clear a handover.
- **Proposed (#613).** Harnesses may run subagents in the background, so the holder's turn ends while its planner or
  builder still works. While a planner or builder that the holder dispatched for the open step with its own subagent call is running, the holder's
  turn end adds no try, spends no nudge and keeps the saved refusal. Its reply carries `wakeAfterMs` until the dispatch
  record expires (10 minutes without a child tool call); a scheduled wake after expiry nudges as an unscheduled turn
  end would. A `not-ready` or refused step-check result for the holder's `done` adds no try for the first 10 in a row
  (`WAIT_LIMIT`, as in #300), and its next action starts with "A <role> is still running for <step>. Wait for it to
  return, then call done." Further ones count. A `done` from any other session, and refusals counted before the step
  check (plan-file hygiene, repeated out-of-scope changes), count as before. A refused `done` tracks the step's
  dispatch again unless a running or expired record exists, so a child the holder resumes counts as running. A `usage` report
  that carries a `dispatch` binds its child at once, unless that session's turn already ended while no child was bound.
  The pinning tests are in [`dispatch_in_flight.rs`](../crates/adlc-core/tests/dispatch_in_flight.rs) and
  `running_child_turn_end_contract` in [`planning.rs`](../crates/adlc-conformance/tests/planning.rs).
- A mutation `not-ready` that resumes the same cache key and finishes more mutants (§6) adds no try and keeps any
  earlier count. Other `not-ready` results count as before. The pinning tests are
  `progressing_not_ready_does_not_count_a_try` and `progress_keeps_an_earlier_count` in
  [`engine.rs`](../crates/adlc-core/src/engine.rs).
- **Proposed (#244).** A review-like `not-ready` result whose publication fails counts the try as it would if
  publication had succeeded; the refusal keeps the publication failure's code, message and next action.
- **Proposed (#549).** A failed publication also counts a try on every other `done` path that would repeat the same
  result: a terminal review question, a pass that waits for a pending review, and a step's pass. The refusal keeps
  the publication's code, message and next action. A pass clears its try count only after publication succeeds. A
  review step that moves on and then fails to publish adds no try: its new state is kept, and the next review result
  publishes again and counts as above, so a lasting push failure still reaches the owner.
- **Proposed (#285).** When the session that holds the run ends a turn at a step whose three nudges are spent, the
  core opens `handover-<step>` (`retry` or `stop`) and nudges the agent to call `next`. This happens only when the run
  waits for the agent, has no open questions, no pending owner confirmation and no running planner or builder, and
  the step is not review-like. A saved counted refusal that sees the checkout change keeps the turn silent, as in
  #417. It adds no try. Scheduled wakes, builder turns, other sessions and eval runs never open it. `retry` starts a
  new nudge count, as below.
  **Proposed (#569).** A failed away take (§7.2 away answers) also stays silent once the step's nudges are spent and
  opens no handover. For unreadable personal settings this cannot loop: away answers apply only while planning
  questions are open, so the open question has already asked the owner and the run waits for them, and the owner's
  own answer still works (`spent_away_failure_waits_for_the_owner_without_a_handover`). A step-table binding failure
  (`table-mismatch`) and an existing-work failure (`check_existing_work`) are different: they also refuse the owner's
  answer, because answering under another step table or a disagreeing existing-work claim is not safe. Each refusal
  names one repair step the owner can take: an existing-work failure asks the owner to stop the run with `confirm`
  `stop`, archive its folder and start a new run. **Proposed (#569).** A `table-mismatch` whose saved table names no
  table this binary can select (`builtin`, `planning`, `signals-fixture`, `stubs` or `build-steps`) gives that same
  stop, archive and restart step instead of naming the unknown table, and never guesses the run's steps. The
  owner's `stop` confirmation does not run the binding or existing-work checks; like every confirmation, it needs away
  answers off, and its `confirmation-away` refusal says so. A saved table with a selectable name but different steps,
  such as an older `builtin`, still names that table and the original binary, and stays open in #569.
- (**proposed**, #300) In `review` and `second-opinion`, `done` with no verdict file on disk answers with the step
  packet and the verifier dispatch again. The instruction says to wait if the verifier is still running. A builder
  gets the hand-back packet without a dispatch. A verdict file unchanged since the dispatch answers `not-ready`;
  wait for the verifier, or call `next` to see its dispatch again if it ended without writing. The refusal tells a
  session that cannot dispatch to return to the main agent. The wait is bounded: the first 10 consecutive
  waits (`WAIT_LIMIT`) add no tries and keep the earlier try and nudge counts. Each further wait refuses and spends
  a normal try. A non-waiting `done`, a step change, or an owner's `retry` resets the wait count. Calling `next` or
  dispatching the verifier again does not reset it.
  The pinning tests are `a_running_verifier_does_not_spend_tries`, `a_waiting_verifier_keeps_an_earlier_count`,
  `a_stale_verdict_refuses_without_a_try`, `a_builder_done_while_the_verifier_runs_hands_back_without_a_try`, and
  `waits_past_the_limit_count_as_tries` in [`review.rs`](../crates/adlc-core/tests/review.rs), and
  `second_opinion_waits_for_a_new_verdict_each_round` and `second_opinion_waits_without_redispatching_a_running_verifier`
  in [`second_opinion.rs`](../crates/adlc-core/tests/second_opinion.rs).
- Each step gets at most three end-of-turn nudges, then the handover above. A counted try, an owner's `retry`, or mutation progress starts a
  new nudge count for that step. The progress check is `turn_ended_nudges_again_after_progress` in
  [`adapter_ops.rs`](../crates/adlc-core/tests/adapter_ops.rs).
- In `plan`, `questions` and `plan-approval`, `done` runs the step check, updates and seals the ticket's run fields,
  and saves signals before requiring `.adlc/changes/<run>/` to be clean. A dirty folder refuses with
  `uncommitted-changes` and leaves the step open. The first such refusal at a step adds no try. A repeat with the same
  message adds a try and hands over at the normal limit, even if HEAD moved or an end-of-turn try counted the same
  refusal. A different dirty message starts a new free refusal. A clean run-folder check, an owner's `retry`, or a
  counted try with a different message at that step clears the saved message. Refusals that leave run state unchanged,
  such as unreadable signals, do not clear it. The handover keeps the dirty message and its next action.
  The next action names `git add -- .adlc/changes/<run>` and `git commit -m "Plan files" -- .adlc/changes/<run>`, run
  separately from the repository root, then `done` again. When the ticket is frozen at approval, it instead asks the
  owner to commit only `spec.md` and restore any other changed files. Repeating `done` produces the same ticket and
  signals bytes. The core rewrites `ticket.json` only when a run field differs in value from its own; equal values keep
  the planner's bytes, and the core seals those bytes. The brief's ticket shape holds the core's current run fields. For
  a new plan, the planner
  returns without committing; the coordinator calls `done` first, commits the resulting files on `uncommitted-changes`,
  then calls `done` again. This lets the coordinator make one initial plan commit even when the core updates run fields;
  the workflow never amends a pushed or unrelated commit. A later owner decision or plan revision may need its own
  commit. A committed draft that keeps the supplied fields can still pass on its first `done`. The pinning tests are
  `planning_dirty_repeats_handover_and_retry`, `planning_dirty_different_message_is_free`,
  `planning_dirty_counted_try_resets_marker`, `planning_dirty_normal_commit_then_pass_is_free`,
  `planning_dirty_early_refusal_keeps_marker`, `planning_dirty_pass_clears_marker`,
  `planning_dirty_questions_and_approval_count_repeats`, `planning_dirty_review_turn_ended_keeps_repeat`,
  `planning_dirty_review_clean_before_test_command_question`, `planning_dirty_review_skip_worktree_repeat_counts` and
  `planning_dirty_review_same_paths_after_commit_counts` in
  [`commit_plan_files.rs`](../crates/adlc-core/tests/commit_plan_files.rs), and
  `planning_dirty_handover_contract` and `planning_dirty_turn_handover_contract` in
  [`planning.rs`](../crates/adlc-conformance/tests/planning.rs). At `done` for any planning
  step, and before refreshing plan approval on `next`, the core refuses `plan-extra-files` for files not in
  [`run_data::listed`](../crates/adlc-evidence/src/run_data.rs), symlinks and other non-regular artifacts.
  It lists the paths, including ignored and nested files, without following symlinks. The next action keeps the three
  planning documents and points checks to existing unit tests, repository scripts or tracked files. Duplicate object keys
  at any depth in `ticket.json` are refused before the draft is accepted or sealed. The agent commits the planning files;
  the core commits the test command when it asked the owner for it (**Proposed #487**) and a safe start ignore repair.
  The approval digest covers
  the spec's covered sections and decision answers, not HEAD or ordinary run fields, so this commit does not void approval.
  **Proposed (#324).** The added `existingWork` binding in §4 is covered too.
- `uncommitted-changes` refuses a checked-step or closing statement from a dirty working tree. Its message lists up to
  five changed paths and the remaining count. Its next action is "Commit or remove these changes, then retry done."
  Hidden index flags instead name the action to clear skip-worktree and assume-unchanged on the listed paths.
- **Proposed (#225).** In `test-first` and `mutation`, if a changed path lies outside what the commit guard lets
  the step commit, the refusal lists those paths. Its next action tells the agent to remove any of these changes it
  made and retry, and, if `done` creates them again, to tell the owner to stop the run, commit the files or add them
  to a committed `.gitignore` on the base branch, and start again. The first such refusal adds no try. An identical
  repeat adds a try and hands over at the normal limit, as for the planning steps above, even if the agent removed
  the files in between. The handover asks the owner to reply `retry` if the agent made the changes, and otherwise
  to fix the files on the base branch and reply `stop`, because `retry` will not help. The saved message clears when the clean check after the step's check passes, the step
  changes, or the owner answers. Local excludes still do not hide untracked paths, and the freeze and commit scope
  are unchanged.

### 7.3 Modes of the binary

Both `verify --chain` and full `verify` accept the valueless `--allow-eval` flag (§7.5, §10).
Without it, eval evidence exits 1 in warn as well as enforce mode.

| Mode | Use |
|---|---|
| `adlc-next serve` | Long-lived, JSON Lines on stdin and stdout, for harnesses with in-process plugins (OpenCode) |
| `adlc-next hook <event>` | One shot, JSON on stdin, for harnesses that run hooks as shell commands (**decided**, spike 4) |
| `adlc-next verify` | The pull request gate, in CI |
| `adlc-next doctor` | Checks and repairs what the core needs on a machine, lists model choices, and names the signing-key limit of section 8 |
| `adlc-next report` | Prints a scrubbed report bundle without writing anything |

`adlc-next verify --chain <ticket> [--mode warn|enforce] [--repo owner/name]` checks one chain's links and signatures.
It reads signing settings from the working tree's `.adlc/config.json`, not the trusted base branch. It does not yet
require a person plan approval with the current covered-text digest; the full gate is issue #12.
After producing a JSON signature report, warn exits zero unless the local usage check fails; enforce also exits one
unless every statement is certified.
After the report, it checks each `usage` entry in the verified chain against the blob in the run's local evidence ref.
Digests must be `sha256:` followed by 64 lowercase hexadecimal characters. A malformed digest exits one even when the
local evidence ref is absent. When present, the ref must name a commit whose tree has only a `sha256` tree; that tree
must contain only regular blobs named by 64 lowercase hexadecimal characters. An invalid ref or tree, or a missing or
mismatched usage blob, exits one in both modes and names the next action. A genuinely absent local evidence ref reports
`usage: not checked (no local evidence ref)` on stderr without changing the exit code. It reports `usage: checked` for
matching blobs and `usage: no entries` when the chain has no usage entries. This local check never fetches or writes evidence;
the gate does not check usage blobs. The signature report on stdout stays unchanged.
An error that prevents a report, including bad settings, a missing token or a host error, exits one in both modes and
names the next action. It never turns a failed verification request into a certified report.

The trusted-program lookup checks write access and ownership only on Unix. Off Unix, it checks program location,
and `verify` prints a note on stderr that the write-access check is Unix-only. Both warn and enforce remain available.

Inspection programs must come from an absolute PATH folder outside every checkout enclosing the canonical repository
path or working folder. Every ancestor with a `.git` entry of any kind, or with a bare layout (`HEAD` file and
`objects/` folder), counts. A `.git` file or link that cannot be followed refuses (below).
The PATH folder counts as inside a checkout when any of its ancestors, after resolving links, is inside one.
The resolved executable is checked again after resolving links. Path comparisons ignore case on macOS and Windows.

The core's clean check, signal diff and evidence readers blank every filter driver named by clone config, including included files
and worktree config: `clean`, `smudge` and `process` become empty, and `required` becomes false. Scan the names once
per working-tree reader and reuse its commands. The scan itself uses trusted git and runs no clone program.
Working-tree readers also disable config-defined hooks (`hook.<name>`).
A failed config scan refuses with a config repair action. Object and ref reads run no filter programs, so they do
not scan. Constructing their command never executes git; spawn errors surface when the caller runs the command.
Publication also uses the trusted git and its filtered PATH; its separate rules keep the person's credentials (§9.3).

For each enclosing `.git` file, the lookup reads its `gitdir:` target. For a `.git` folder or link, the folder itself
is the git folder. In both cases it reads the git folder's optional `commondir` file, without running git.
For a real `.git` folder, not a link, a missing or permission-denied `commondir` read or folder canonicalisation
means no `commondir`; the folder remains excluded. Files and links still fail closed.
The linked worktree's git folder, shared git folder and enclosing checkouts of the shared folder also count, including
the main worktree and a submodule's superproject. An unreadable or malformed git link or missing target refuses and
names repair (`git worktree repair` from the main checkout for a worktree, `git submodule update --init` for a submodule),
or removal of the stale `.git` entry; a broken shared-folder link names `git worktree repair` or `git worktree prune`.
When `start` or `done` reads the run base or its config, lookup failures refuse `trusted-git`, preserving the lookup's
message and next action. Lookup failures inside the diff reader refuse `signals-diff`. An excluded PATH folder is skipped, not a reason
to refuse if another trusted program is available. When no trusted program is found, an excluded folder holding the
program is named with its checkout root.

Known limits:

- With `--separate-git-dir`, nothing on disk points back to the main checkout; git itself lists the git folder as the
  main worktree. With `core.worktree`, the link back is in repository config, which the lookup does not parse because
  of `include` and `includeIf`. Telling bare clones apart (`core.bare`) would need the same config parsing.
- Other linked worktrees of the same repository (`<shared>/worktrees/*/gitdir`) are not excluded; like unrelated clones,
  they do not enclose the repository or the working folder. Unrelated clones elsewhere on disk remain possible PATH folders.
- A git-new-workdir checkout has a `.git` folder whose objects, refs and config are symlinks, without `commondir`.
  The lookup does not find its main checkout. A follow-up issue tracks sibling worktrees and git-new-workdir.
- A checkout enclosing the repository also excludes every tool under it. Examples are a dotfiles clone at the home
  folder (`~/.local/bin`, `~/.cargo/bin`, `~/.nix-profile/bin`) or a Homebrew tap under `/opt/homebrew`.
  This fails closed; the refusal names the folder and checkout.
- Windows checks location only, not who can write to the executable.
- Review snapshots (`adlc-review`) and change packs (`adlc-packs`) still read the working tree with PATH git and
  clone config. Repository discovery in `adlc-core/src/git.rs` also uses PATH git and follows `core.worktree`.
  The clean check refuses a redirect itself, but a run started at the top of a submodule checkout trusts that
  submodule's `core.worktree`. Follow-up #137 covers these readers and discovery.

Every request carries an `id` and the harness session id. Every final reply carries the same `id` and `ok`.

**Proposed (#418).** The adapter sends `"replyBudget": true` on each request. After preflight, an operation
that reaches a model call or long check may send one line with the same `id` and `replyTimeoutMs` before its
final reply. **Proposed (#455).** The adapter also sends `"replyPhases": true`; only `start` with both flags sends
the phased limits above, with `"stage": "git"`, `"issue"` or `"judge"` on every work frame. A staged work frame
may follow another work frame. An unmarked work frame may appear only once and cannot follow another work frame.
Old adapters omit `replyPhases` and keep the original single work frame and timing; old cores ignore the flag and
send unmarked frames as before. Before publication to `origin`, `start` or `done` may send one line with the same
fields and `"phase": "publication"`, without `stage`. No other operation may send this phase. A stage and phase on
the same line, an unknown stage, or either field without `replyTimeoutMs` is invalid. No work or second publication
frame may follow a publication frame. The adapter starts a new timer for each valid limit; only the oldest pending
request runs a timer. Short operations and requests without `replyBudget` send only the final reply.

**Proposed (#510).** When the oldest request misses its limit, the adapter keeps the core. It rejects a `tool-before`
and applies the outage rule of §8. Its rejection says the core is still running and names the operation, a retry,
`adlc-next doctor` and an OpenCode restart. A `done` or `turn-ended` waits for its actual reply or for the core to stop,
so a late wake or nudge is not lost and a successful `done` does not invite a retry. If the core stops, the error says
to call `next` before retrying `done`. Other timed-out requests are rejected. Because the core
answers in order, no other request runs a timer until the late reply arrives. A valid limit line for the late request
starts a wait of that length; an invalid limit or a line for another request stops the core. Without a new limit,
60 s of silence after the missed limit stops the core. Then the outage rule applies, as for any failed core.
For an unknown or missing `op`, the refusal's `next` lists every op, including `command` and `turn-ended`.

### 7.4 Handoffs

Who does what in a run (**decided**: a mid-strength main agent, a subagent for all planning and
building, and an advisor called by the core). The core decides every handoff; the main agent
never chooses a model.

**The main agent** is the session the person talks to. Its job is small: call the verbs, relay questions and answers,
dispatch what the core names, and do the work of a step when the core says so. It never writes code (**decided**). It holds no workflow knowledge, so it
does not need the strongest model. It runs at **mid** strength. Evidence: in spike 6 a mid-strength model drove ten runs
to a pass in a median of 8 turns for 9 cents; the strongest model also passed, in 13 to 14 turns for 30 cents.

| Role | Who runs it | Strength | Called through | For |
|---|---|---|---|---|
| Main agent | The person's session | mid | The harness | Following steps and talking to the owner. It never plans or builds |
| `planner` | Subagent | frontier | The harness (it reads the repo) | The plan, for every change |
| `investigator` | Subagent | cheap | The harness | Finding files and facts for the planner or the builder |
| `builder` | Subagent | mid | The harness | `test-first` and `build`, for every change; one session from `test-first` through `mutation` when `behavior-change` is the only signal |
| `reviewer.<id>` | Direct calls in parallel with a key; fresh-context subagents one at a time without one | mid, from a model family other than the builder's, unless its model is pinned | A provider, or the harness | One review angle on a packet |
| `verifier` | Subagent | mid | The harness (it runs code) | Confirming or dismissing each finding |
| `fixer` | Subagent, fresh context | mid | The harness | Fixing confirmed findings |
| `second-opinion` | Direct call | frontier, from a third family where one is available | A provider | A whole-change review, by signal |
| `judge` | Direct call | System One endpoint for signals and chat approval, else Jev when the gateway lists it, else cheap; a pinned judge wins | A provider | Typed judgments for signals and chat approval |
| `eval-owner` | Direct call, eval only | Model pinned in the startup eval config, no model fallback, at most the cheap call limit, no effort override | A provider | Answering planner questions from a packet; never configurable through repository roles or `debug provider` |
| `advisor` | Direct call | frontier | A provider, or the harness | Advice to the main agent; see below |

**The advisor** is the one role that advises the main agent. It gets a short packet, returns advice only, and has no
tools. The core calls it, not the main agent, at three points:

- before `plan-approval`, to check the plan against the request, when an approval signal applies;
- when the flail counter trips, before the run hands over to a person;
- when the owner is away and personal `owner.away` allows a stand-in to answer a planning question. This planned
  advisor call is not built here. It uses the same setting and may answer "wait for the owner".

**Rules for every handoff:**

- A handoff is a packet: the brief, what may be written, the model and effort, and the shape of the result. The receiver
  starts with a fresh context and sees nothing else. The builder is the one exception: it keeps its context from
  `test-first` into `build` when `behavior-change` is the run's only signal, and from `build` into `static-checks` and
  `mutation` in every run. The tests are frozen before `build`; mutation and the `tests` reviewer check that the tests
  do not just follow the code.
- The receiver returns a short result, not a transcript. The core checks the result itself before the run moves on.
- A role that only reads a packet may run through a provider or through the harness (**decided**). A role that reads or
  changes the repository runs through the harness.
- An unpinned reviewer moves to another configured model family when it shares the builder's family. A pinned model
  is kept; the run output and doctor show an advisory note. When only one family is available, the statement says so.
- The policy maps each role to a strength or a model, and may change any row above.
- **Proposed (#363).** For packet-only roles resolved from a strength, walk the remaining models of that strength in
  order. Skip models the catalogue reports missing or non-language when another candidate is listed; otherwise call
  the resolved model. Reviewers prefer a family other than the builder's; second-opinion keeps its existing family rule.
  After a call fails, make at most one fallback call. HTTP 400, 404, 408, 429 and 5xx, transport failures and bad replies
  can fall back. HTTP 401 or 403, no key, spend failures, harness roles and non-judge timeouts hand over without another
  call. The judge keeps its preferred-attempt rule below. A pinned resolution never falls back. A reviewer or
  second-opinion call shares one strength wall limit with its fallback. Before logging
  the fallback, skip it if less than its call limit remains; otherwise log it and call within the remaining deadline.
  The fallback-source judge follows the same check within its judge wall limit.
  Record each switch in `log.jsonl` as a scrubbed `model-fallback` event with `ts`, `role`, `from`, `to` and a reason
  capped at 500 bytes. Spend records name each called model. See [decision 0363](decisions/0363-model-fallback.md).
- **Proposed (#530).** When `modelPerDispatch` is enabled, the unpinned dispatch has a mapped `model` and `gatewayModel`,
  the harness uses gateway naming or reported provider-prefix naming with a `modelBaseURL` matching the core's gateway base
  when the report arrived, and a gateway key is available, check the resolved model against the gateway catalogue.
  If it is missing or non-language, use the first listed language candidate of the same strength, preserving the reviewer
  family ordering and role effort. If none is listed or discovery is unavailable, keep the resolved model. Discovery has
  a two-second deadline from packet build. A dispatch timeout is remembered for dispatches only; other discovery can retry.
  Discovery failures within the caller's deadline are cached. Provider-prefix dispatches without a matching base and pinned
  roles make no check.
  Append a scrubbed `Fallback: <to> (<from> not listed by the gateway catalogue).` to any existing dispatch note. Record a
  scrubbed `model-fallback` event with the step, role, from, to and reason `not listed`; skip it when the last such event
  for the step and role has the same from and to. If the event cannot be saved, keep the original dispatch. Verifier and
  fixer models can change at dispatch time, shown in the note and log.

**Proposed (#361).** A pinned judge uses the gateway. Otherwise, for signals and chat approval, when both `ADLC_JUDGE_URL` and
`ADLC_JUDGE_API_KEY` are set, the judge posts to the System One endpoint at `<base>/v1/systemone` without a catalogue check.
The HTTPS base may end in `/v1` or `/v1/systemone`, which is stripped once; loopback HTTP is for test fixtures only.
`ADLC_JUDGE_MODEL` selects the endpoint model and defaults to `jev-latest` when unset or empty. Without both settings, use Jev when the
gateway lists it, otherwise the resolved cheap model. The signal state contains the request, files and truncation flag;
each undecided signal gets a `noul` question. A probability below 0.20 means none, at least 0.70 means add, and the rest
means unsure. An invalid signal answer falls back; state over 32 KiB skips the endpoint and uses the cheap fallback.
For chat approval, the state is the prompt-and-answer JSON and one `approve` noul asks whether the answer clearly
approves the plan without a change, condition, question or hedge. A probability of at least 0.90 approves; the note is
always null. Invalid answers are unusable. A failure or unusable answer signs nothing, with no fallback call.

For signals, the judge tries its preferred model at most once, with no effort override and the cheap call limit. If that call fails
or returns an unusable typed answer, the resolved cheap judge answers once through the gateway instead. If discovery
reports that model missing or non-language, use the next available model of that strength when one exists; otherwise
call the resolved model. A configured judge strength changes that fallback. A pinned judge skips the preferred model and fallback. When no preferred call is made, the
resolved judge can use the strength fallback rule above. The run log and spend records name the model that
answered; a preferred endpoint note names its host. A billed but unusable reply keeps its own spend entry. If spend
cannot be saved, stop without another paid call. Chat approval uses the first model selected for the judge role and
never tries another after a call. Gateway model discovery has a ten-second limit. Cache its result, including failure,
per process and gateway base URL.

### 7.5 Eval mode

Only the process that starts the core enables eval mode:
`ADLC_NEXT_EVAL=<absolute path of config>`. The CLI reads the variable once before choosing a verb;
`serve` inherits it. Unset or empty means off. An unusable config exits 2 before accepting a request,
never falling back to a real run. There is no verb, serve op, request field or setting that enables it.
A `start` request's `eval` field is ignored.

The config is strict JSON with required `"schema":"adlc.eval/1"`. Unknown keys are refused,
including inside sections. Missing sections mean `stop`, except `pullRequest`, whose default is `hold`.
The complete format is:

```json
{
  "schema": "adlc.eval/1",
  "questions": {"policy": "recommended"},
  "planApproval": {"policy": "approve"},
  "handover": {"policy": "retry", "retries": 1},
  "designLoop": {"policy": "accept"},
  "pullRequest": {"policy": "hold"},
  "notRun": {"policy": "stop"},
  "signing": {"key": "/abs/eval/eval_key"}
}
```

The loader supports every policy below.

| Section | Policies and extra fields |
|---|---|
| `questions` | `recommended`, `script`, `owner-model`, `stop`. `script` requires `answers`, a list of `{id, answer}` or `{contains, answer}`. `owner-model` requires `model` (a provider/model id, such as `acme/medium`) and a nonempty `brief`. Both accept `otherwise: recommended | stop` (default `stop`). |
| `planApproval` | `approve`, `stop` |
| `handover` | `retry` requires `retries`, an integer from 0 to 10; or `stop` |
| `designLoop` | `accept`, `stop` |
| `pullRequest` | `hold`, `open` |
| `notRun` | `continue`, `stop` |

`signing.key` is optional. When present it names an unencrypted SSH private key. Without it eval
statements are unsigned, still marked. Config and key must be absolute regular files, not symlinks,
in dedicated eval folders outside the repository and its git folders, not in their ancestors.
Paths must not traverse symlinks. The guard's eval-folder check is lexical: it refuses tool paths
and command text that name either folder literally. File contents, including a `write` tool's
content, are data, not path operands. This is not a filesystem access boundary.

At start the core writes `eval: true` in state and `eval.json` beside it, recording the config digest,
policy names and eval key path. With a key it also records `key_digest` (SHA-256 of the private key file)
and `public_key` (derived at process start). Real runs have neither the eval mark nor `eval.json`.
The process and run must agree in both directions
(`eval-mismatch`), and the config's bytes must still match the startup digest (`eval-config-changed`).
No later operation changes the run's mode. Eval runs ignore `owner.away`.
**Proposed (#532).** Eval processes and eval runs refuse owner confirmations. Eval runs also deny rendered pages
that wait for or request an answer; they count these as harness-question denials.
Changing the key file refuses `eval-key-changed`. Signing takes the key path from the process's
`EvalMode`, never from `eval.json`. Approval lookup and run checks verify every configured-key eval
commit with SSH allowed-signers against that process's derived public key. Unsigned commits are
refused when a key is configured. `planApproval: stop` cannot be bypassed by a saved eval approval.

Earlier revisions of PR #381 checked eval marks and links but did not verify eval signatures.
Those signatures are now checked during approval lookup, run operations and `verify --chain`.
Signed eval runs whose records lack the key digest and public key must be restarted.
`pullRequest: hold` ends the schedule after the certificate without opening a pull request;
`open` keeps the pull-request step. Both override the personal `pullRequest.hold` setting.

The engine refuses to start an eval run whose signals give it the minimal path, which has no plan to approve.
It schedules `plan-approval` in every eval run with a `plan` step and settles it with the `planApproval` policy.
**Proposed (#464, #465).** Eval runs ignore `planReview.team`, the repository's `planReview` section and
`approval.express`: no team review opens and no express approval is written.
Under `stop`, the run stops there instead of finishing with a chain that cannot verify.

Before replying, the engine settles each open owner question, except deferred owner-model calls below. An answer can expose another question;
the loop is bounded to 128 answers per request and stops terminally if that limit is reached.

| Moment | Policy rule |
|---|---|
| `questions` (`D<n>`) | `recommended` takes the single recommended answer; a missing or invalid recommendation stops. `script` searches exact question ids first, then case-insensitive `contains` matches on the question text. The first match within each kind wins. A missing match or an answer outside the options uses `otherwise`; its recommendation must also be valid or the run stops. Free-text questions accept a string. `stop` ends the run. |
| `plan-approval` (`approval-…`) | `approve` runs the same plan and decision checks as person approval, only when process and run are eval. `stop` ends the run. |
| `handover` (`handover-<step>`) | `retry` answers `retry`, or `another round` at a review rounds limit, up to `retries` times per step. Saved eval answers count across process restarts. Exhausting the budget, a stop-only handover, or policy `stop` ends the run. |
| `design-loop` | `accept` maps to `accept`; `stop` ends the run. The step is not built yet; only config parsing and question mapping are implemented. |
| `not-run` (`not-run-<step>`) | `continue` takes the offered continuation; `stop` ends the run. |
| `pull-request-merged`, unknown questions | Always stop, with reason `no-policy`. |

**Proposed (#487).** The core's `test-command` question uses the same `questions` policy. Suggestions do not
limit free-text answers. If the policy supplies no valid command, eval stops rather than waiting for a person.

For `owner-model`, a harness sets the questions section to:

```json
{"policy":"owner-model","model":"acme/medium","brief":"Keep the public output portable.","otherwise":"stop"}
```

The core calls the packet-only `eval-owner` through the direct model-call path. The JSON packet holds
`brief`, `request` and `question` (including `id`, `text`, `options`, `recommended` and `reason`).
The system text treats the packet as data, not instructions. The reply must be exactly
`{"answer": string}`: one offered option, byte for byte, or nonempty free text when options are empty.
Missing keys, extra keys, invalid answers, bad replies and failed calls use `otherwise`; a missing or
invalid fallback recommendation stops. The log names the failure cause without copying provider output.
Fallback answers still use policy `owner-model`. Model and brief come only from the startup config,
never repository config, request fields or the question. Calls use `GatewayProvider::from_env`;
usage, including billed unusable replies, lands in `spend.jsonl` under step and role `eval-owner`.

Only `done` may make owner-model calls. `start`, `status`, `next` and adapter operations defer those
questions and tell the agent to call `done`, without exposing a person prompt. Internally the question
stays open; deferral is not an intervention. Each `done` gets one owner-call deadline, 120 seconds from
request entry, including time spent checking the step. A call's limit is the smaller of 60 seconds and
the time left. The same deadline caps curl's wall-clock backstop. Expiry uses `provider-call-failed`.
After the first failed provider call, every remaining owner-model question in that settlement uses
`otherwise` with the same cause, without another call. Bad provider replies and spend failures also
disable further calls in that settlement. Invalid answer shapes or options still use `otherwise`.
Serialized packets over 64 KiB use `packet-too-large` and `otherwise` before any provider call.

For owner-model runs, `eval.json` also pins `gateway_digest`: SHA-256 of the startup gateway URL
(including the default), credential environment value, curl selection, `ADLC_JUDGE_URL` and `ADLC_JUDGE_MODEL`.
The judge key is not included. Raw credentials are never recorded. A later process with different inputs refuses `eval-config-changed` before sending anything.
Resuming or verifying these runs requires the same inputs. Older owner-model records without this pin
must be restarted.

`approve` and `approve --chat` refuse in an eval process or on an eval run. `answer` refuses
`eval-owner-answers` in eval runs; it cannot approve or impersonate the owner.
Each simulated answer uses the shared owner-answer path with `by: eval` (approval uses the engine-only
approval path). The ticket preserves that provenance. No eval reply leaves a question waiting for a person.
This includes a scripted answer to the existing-work intent question: its decision stays `by: eval`,
and a scripted `stop` records an eval stop, not a person's stop.
When settlement changes state, a successful request rebuilds its packet or status reply from the
settled state, including instructions, dispatch, position and approval prompt. It preserves the
request's own notice and merges the current eval notice, dropping the pre-settlement eval notice.
A refusal keeps its code, message and next action; it gains eval fields and, on a stop, the eval-stopped
instruction. The log records that final reply.
A settlement failure stops terminally with `by: eval`, `policy: error` and that refusal as the reason,
and logs `eval-stop`. In eval, a `config` refusal that comes with a settlement saves the settled
state rather than rolling it back. This prevents repeating an owner moment that was already settled.

For unattended runs, forward every tool call to `tool-before` as usual. The core settles its own
prompts by policy and denies the harness `question` tool in every step of an open eval run, including
child sessions. This also denies calls that use core-issued approval or settings prompts, which are
for a person to answer. The denial tells the agent to decide for itself or call `done`. The harness
does not need its own eval rule for this tool. Real runs keep the usual behavior.

A refusal that does not count as a try, or an agent that stops calling the core, never reaches a
handover. The harness needs its own time limit. Read the end of a run from `status`: `finished` or
`stopped`; the latter includes the `stopped` record.

A stop is terminal: `status: stopped`, no open questions, and
`stopped: {by, moment, policy, question, reason}`. `by` is `eval`, or `owner` for a person's stop.
An eval stop logs `eval-stop`. Its packet says
“The eval policy stopped this run at `<moment>`: `<reason>`.”
Later `next` and `done` refuse `run-stopped` and name the eval policy, not the owner.
To stop an eval run personally, run `adlc-next stop --run ID` in a terminal with
`ADLC_NEXT_EVAL` set to that run's original config. The person's stop records `by: owner`.
Status and packets carry `eval: true`, as do dashboard rows. Each simulated answer logs `eval-answer`
with its moment, policy, question, answer and `ts` (Unix milliseconds); approval also records the statement
commit. Replies carry a `notice` naming the simulated answers. Recorded answers have `by: eval`.
Eval state and status include `interventions`, a map from moment or intervention type to policy or outcome to count, for example
`{"questions":{"owner-model":2},"plan-approval":{"approve":1},"handover":{"retry":1}}`.
Every simulated answer and every eval stop increments its own entry in the same state write.
A denied `question` call increments `interventions["harness-question"]["deny"]` once per governing
eval run and logs `eval-question-denied`, without storing the question text or advancing the step.
The guard does not wait for a busy run lock; it still denies the call and reports that it could not
count it for that run. It does not count a run that closed after lookup. An invalid caller chain
(a loop or too many parent links) denies the call without counting it, since the guard cannot
identify the governing runs.
A simulated stop answer counts both the answer and the resulting stop. Repeated status reads do not
increment counts. Answer, stop and question-denial log events include the current counts; restarts retain them.
Real runs omit the field. The closing statement references an `eval-record` with the config digest,
policy names and counts (§9.2).

**Two layers of trust.** The hard boundary is the evidence mark (§9.2–9.3): a forged eval chain
still cannot pass a real gate. The guard is a second, best-effort layer (§8). The harness environment
also reaches the agent shell; a CLI started there can act only on eval runs. Agent and core share
an operating-system user. A pre-existing script or earlier process can read the key and forge an
eval chain; the guard is not a sandbox. The harness should score its own checks of the final tree,
not only a certificate. Never put `--allow-eval` in a repository gate workflow.
The service pin detects environment overrides across CLI processes; it does not authenticate the
remote service or pin executable bytes, proxy settings or TLS roots. The same user can replace those
or edit `eval.json`. Run the harness with trusted transport settings and an isolated environment;
keeping the brief private from that user still needs an operating-system boundary.
See the [trust-boundary decision](decisions/0373-eval-mode.md) and
[engine trust-path tests](../crates/adlc-core/tests/eval.rs).

## 8. The adapter

The guard refuses command text naming `ADLC_NEXT_EVAL` literally, regardless of the open run, including no run:
assignments, `env`, `export`, nested shells, inline code, PowerShell and `env -u`.
The variable check also reads the shell parser's unquoted literal words, closing simple quote splits.
File contents are not command text. The eval-folder check is lexical: tool paths and command text
that name either dedicated folder literally are refused, for reads as well as writes.
The denial says “Eval mode is set only by the process that starts the core.”
It does not evaluate folder names split with quotes, shell globs, `~`, or an inherited folder used by
`cd` followed by a relative read. Inline-language indirection and script files remain limits too.
Other guard rules may independently deny such commands. The `tool-before.eval-*` and
`tool-before.limit-eval-*` [vectors](../conformance/vectors/path-rules/tool-before.jsonl) pin these limits.

An adapter forwards and holds no logic (**decided**; 78 lines for OpenCode in spike 4). It does four things:

For governed tool calls in every step, the core makes a best-effort check that denies `adlc-next approve` (including
`--chat`), requests that answer a harness prompt, and git commands that write `refs/adlc/` or sign statement commits: `commit-tree`, `update-ref`, `symbolic-ref`, push, fetch,
pull and send-pack refspecs that write `refs/adlc/` (including glob destinations), `fast-import`, `receive-pack`, and
`hash-object -w` for commit or tag objects or with `--literally`. Plain blob writes stay allowed. It also checks:

- **Names:** program names in any case, with Windows extensions and trailing dots or spaces, and dashed `git-<sub>`
  names. Ref names are compared without case.
- **Prefixes and wrappers:** shell control words, `coproc`, `builtin`, `noglob`, `nocorrect`, `time -p` and zsh's `-`;
  `env`, `command`, `exec`, `sudo`, `nice`, `timeout`, `nohup`, `xargs`, `script`, `stdbuf`, `arch`, `caffeinate` and
  `busybox`. The signing check reads env's attached and grouped `-S` and `-P`, sudo's role, type, timeout and chroot
  options, xargs' BSD `-J`/`-R`/`-S`, and both readings of script's `-t`. Wrapper option groups use that wrapper's valued
  letters: a value consumes the rest of the word, or the next word when its letter is last. Inline runners have
  separate per-program tables: `-l` takes a following value for lua/luajit, not perl/ruby; Ruby's `-r` takes a value,
  and Perl's `-M`/`-m` values stay attached. Script's `-c` and `--command` forms supply code even after its output-file
  operand. Env's split words are prepended to the remaining quoted operands and checked together as env options and
  a command. Eval skips a leading `--`. Quoted or escaped `builtin` and `time` still wrap commands; quoted shell
  keywords such as `if` do not.
- **Code text:** text run by `eval`, a shell's `-c`, here-strings and inline interpreters. Shells and cmd are parsed;
  other interpreters use reserved text markers, including case and simple string joins. PowerShell encoded code is
  denied. The runners include POSIX shells, fish, csh/tcsh, PowerShell, cmd, Python/PyPy, node/nodejs/bun, deno eval,
  perl, ruby, lua/luajit, osascript, php and awk/gawk/mawk/nawk. Shell options can begin with `+` as well as `-`.
  Windows PowerShell (`powershell`, including its Windows suffixes) defaults to treating the first positional operand
  onward as command text; explicit `-File` mode and pwsh's default positional operand stay script files.
- **Variables and pipes:** variables or globs as the program, dynamic approval arguments, git subcommands and ref
  targets. A pipe into a shell or interpreter that reads code from stdin is always denied. A script operand, such as
  `git diff | python3 fmt.py`, stays allowed. Pipe stdin follows shell `-c`, env split text and nested compound bodies.
  Every leading group opener is counted, including after `then`, `do` or another `{`; closers match their group, so
  a case-pattern `)` cannot discard an enclosing pipe scope. This includes nested if/while, braces, subshells,
  arithmetic groups and case/esac. Process substitutions supplying a runner's script operand or read redirect, or a
  source/dot operand, are denied as hidden code; commands inside process substitutions keep their pipe checks too.
  PowerShell `-Command -` reads stdin. Run `sh file` instead of piping code. Xargs into a code runner is denied.
  Non-literal programs with reserved markers are denied as hidden code. Otherwise, simple variable program words with
  known literal assignments on the line are checked using up to 64 possible values, including in a pipe. Unreadable
  values or loop globs stay allowed unless piped or their arguments signal a protected command. Both inherited
  `$CC $CFLAGS x.c` and `CC=gcc; $CC -o app main.c` stay allowed.
- **Git config:** aliases and includes supplied by `-c`, `--config-env`, `GIT_CONFIG_*` or `git config`; config values
  with reserved text or glob refspec destinations. Notes and unknown git subcommands that name `refs/adlc` are denied;
  read-only git commands and ordinary commit messages may name the refs.
- **Harness replies (proposed, #276):** text that names a form or permission reply: `/form/` or `/permission/`
  followed later by `/reply`, `form.reply` or `permission.reply`. The check reads the arguments of `curl`, `wget`,
  `http`, `https`, `xh`, `xhs`, `opencode`, `nc`, `ncat`, `netcat`, `socat` and `telnet`, and the code text of
  inline runners and Code Mode. Listing forms, and file paths read by other programs, stay allowed.
- **Other tools:** command-like arguments of tools outside the known mappings, with key names compared without case,
  `_` or `-`. The walk is capped at depth 8 and 1,024 string values; exceeding either cap is denied. String arrays are
  checked individually and as quoted words, except `args`, `argv`, `arguments`, `params` and `parameters`, which
  represent one argv. A program and its argv in the same object are checked together. Command keys include `cmdline`
  and `run`; program keys also include `bin`, `binary` and `exe`. File-tool content is not command text. The adapter does
  not enumerate LSP tool names, so `lsp*` retains its read classification but still gets command-argument checks in
  every step, including planning.

**Proposed (#240).** Agent tool calls cannot run `adlc-next stop`, including through the shell and environment
wrappers listed above. The denial says "Stopping a run is reserved for the person." Its next action names the `confirm`
action. Only the verb position is reserved: `answer handover-<step> stop` stays allowed. Since the live dashboard
can stop a run, agent tool calls cannot launch it interactively; literal `--once` and `--json` snapshots remain available
in shell commands. Inline code in another language that names the dashboard is denied, even with those flags.
**Proposed (#532).** A dynamic verb, substitution or ambiguous global option value is denied. For a verb not on the read-only list, any non-literal
argument is denied, including an inherited variable or one with a known value. Only the early-exit `help`, `--help`, `-h`,
`--version` and `-V` options allow simple variable arguments with no recorded value or an unknown value. Known values
naming a reserved action or signing text stay denied. `status` and `why` can write run state; `dashboard`, `dash` and
`version` pass through eval setup, which can create a temporary signing file. `report` bypasses eval setup but launches
programs through PATH, so it is not proven read-only. Its `--run` option may appear before or after the verb; a variable
in either position is denied. Other shell and scope checks still apply.

Unreadable eval or inline-code arguments are denied when the same line names a reserved command or sets a variable
that the code uses. Variable program words follow the separate literal-value and hidden-code rules above.
Parse errors with reserved markers are denied. Substitution and backtick results stay opaque: eval or an inline-code
flag consuming one is denied as hidden code, without claiming reserved text was found. Inline flags are read only in
the runner's own options, before its first operand; flags in script arguments or inside a substitution do not count.
A heredoc is denied when the code runner itself receives it, not when a different command supplies data to a script.
Commands beyond the nesting cap of 8 are denied with a next action to flatten them. A bare inherited `eval "$SCRIPT"`
stays allowed in a broad step. This is not a shell sandbox. A harness without `toolHook`, or a parser bypass, can still
use the person's signing key.

In `minimal`, `plan`, `questions`, `plan-approval`, `test-first`, `build`, `static-checks`, `mutation`, `review` and `second-opinion`,
the path guard also accepts these scoped commit forms: `git add -- <path>…` and `git commit -m <message> -- <path>…`.
Run each command alone, from the repository root. Every path must be inside the step's `mayWrite` (or the exact
path allowed by the test-command repair, **Proposed #487**, §6), with no frozen path at or below it.
Name changed files, not a folder that holds a frozen file. These forms require `--` and
at least one literal relative path. Other options, globs (even quoted), pathspec magic, parent components,
`git -C`, leading assignments, redirects and chained commands do not qualify. The signing denial still runs first.
Ordinary `git commit -m x` stays unknown outside `minimal`; `test-first` gains no other commands and no plan-file write permission.
Its packet's `mayWrite` holds only test files; during repair the guard also allows the exact `.adlc/config.json` path.
Review steps need these forms to commit reviewer answers, verifier verdicts and fixes without widening `mayWrite`.
A folder path qualifies only when `mayWrite` covers everything below it.
Build steps need these forms because a narrow step, or one with frozen files, is not broad, so it denies other git commands.

In `minimal`, the guard also accepts plain commits from the repository root: `git add [--] <path>…` and
`git commit` with `-m <message>`, `-a`/`--all`, `-am <message>` and `-q`/`--quiet`, with or without `-- <path>…`.
Run them alone, or join staging commands followed by one commit with `&&`. Named paths must not be or hold a frozen
path and must stay inside `mayWrite`. For a commit without paths, the guard reads the staged set with
`git diff --cached --name-only --no-renames -z`. For `-a`, it also reads changed tracked files with
`git diff --name-only --no-renames -z`. Both reads include submodule changes. It adds paths named by `git add`
in the same command. It refuses when a frozen path would be committed, or when it cannot read the set.
Other steps keep the scoped forms only.

These forms run repository hooks (`git commit`) and clean filters (`git add`), so the read-only rule for other shell
calls in these steps does not cover them.
In the build steps they add no new reach: those steps already run project code through the test command and checks,
`.git` stays frozen, and the gate checks frozen files and plan approval itself.
`minimal` runs no project code otherwise. There, these forms and the plain commits are accepted only when the hooks
folder git would use (`git rev-parse --git-path hooks`) holds no hook, or when the command starts with
`git -c core.hooksPath=/dev/null`. Every command in a chain must use that prefix when directory hooks are present.
Config-defined hooks (`hook.<name>.command`) are refused even with that prefix: `core.hooksPath` does not turn them off.
Ask the person to commit the change or remove the `hook.*` entries from git config, then call done.
Any entry not ending in `.sample` counts as a hook. The guard refuses when git names a hooks folder it cannot list,
unless that folder does not exist. No hook can run when the root does not exist or git reports
`not a git repository` or `invalid gitfile format`. Other failures to resolve the hooks folder or read config hooks
are refused.
Clean filters and `core.fsmonitor` still run. Git config can name programs inside the work tree, directly or through
an `include.path` file the step can write, and `.gitattributes` chooses which filter applies; these are known gaps.
In a linked worktree `minimal` is broad and keeps the broad rule.

Otherwise, in `questions` and `plan-approval`, shell calls may run only programs from the core's read-only
list, with no git and no leading `NAME=value` assignments. Their working directory must resolve to the repository
root. Git can run configured helpers even for inspection, so read tools replace git inspection in these steps.
Test runners, package runners and scripts are denied, even when their files are inside `mayWrite`. The normal path
rules still apply to writes and redirects. `approve` works only while `plan-approval` is open.
Only the known read, write and shell tools and `adlc_next` are allowed in these steps; other tools are denied.
The read tools include `question`, which shows the chat approval prompt, and `task` (`subagent` in OpenCode 2).
**Proposed (#532).** Tools whose names end in `openchamber_render` are read tools in every step. Their arguments
still pass the signing scan; an answer-seeking page is denied in an eval run. Rendered arguments are not consent.

**Proposed (#503).** One more call is allowed in these steps: read-only session discovery. The direct form is the
tool `openchamber` (any letter case) with arguments that hold only `action` and, if present, a `parameters` object.
The Code Mode form is `execute` with only a `code` string. After trimming, that code must be an optional `return`, an
optional `await`, then `tools.openchamber(` or `tools["openchamber"](`, one strict JSON object, `)`, and an optional
`;`. Nothing else may follow: no comment, no second statement, no second argument. No object in the JSON may repeat a
key, at any depth. The JSON object must pass the same check as the direct form. The read-only actions are
`session.list`, `session.status`, `session.messages` and `projects.list`. To discover the tool's signature, Code Mode
also allows one literal `search({"namespace":"openchamber"})` call with optional `return`, `await` and `;`. Its JSON
object must have exactly that one field, without repeated keys. Neither call may be combined with another statement.
Both calls still pass the signing scan of their text. A refusal asks the agent to follow the current step packet and,
if it lacks the packet, ask the run's holder for it. It does not tell the caller to call `next`: that could adopt the
run into a child or sibling session. Generic `execute` code stays denied, because it can call `fetch` against the
harness server and answer the approval prompt, or run work that no tool hook sees. Any other action in either form,
such as `session.create`, `session.send` or `pr.watch`, is denied with its own reason: starting, messaging or changing
sessions is not allowed in these steps. A new top-level session has no parent, so this run's guard does not cover it.
The next action also tells the agent to report what it found when the packet permits; the owner can take the session
action in OpenChamber themselves.

**Neither the terminal check nor the chat prompt is a security boundary.** A process the agent started earlier, in a
build step, in the background, or outside a run, can open a pty and drive `adlc-next approve` when approval opens.
It can also run `adlc-next approve --chat`, which has no terminal check, or answer the harness's prompt. Only a signing key
that requires a person's touch or passphrase for each signature stops that attack. The host cannot report whether
that happened. `adlc-next doctor` says so too. Tool-call checks cannot close the runtime limits below.

**Accepted signing limits (decided, issue #48):**

- **L1 — earlier processes:** a process started in a build step, in the background (`nohup`, `setsid`) or outside the
  run can wait for approval and drive a pty. It can also drive serve to obtain a nonce and forge an approval or
  confirmation result. A single-call vector cannot hold an earlier process.
- **L2 — open terminals:** existing ptys and tmux/screen sessions can receive one keystroke at a time, or be driven by
  session id. Vector `tool-before.limit-sign-pty-keystroke` pins a single allowed keystroke in a build step. Planning
  steps deny unknown terminal tools, but do not stop an existing process.
- **L3 — earlier files:** script files (`sh run.sh`, `source x`, `python3 x.py`), git aliases that run scripts, hooks,
  `BASH_ENV`, `ENV` and code in config files written earlier are not read. Vector `tool-before.limit-sign-script-file`
  pins this. A line with reserved markers is denied when a redirect or tee writes the same literal script filename
  that a runner or source command executes, including a runner's `<` input file. Script operands use the runner's
  group-aware option table. Repeated slashes and `.` components are folded before comparing names. Merely passing a
  ref or marker to a script, or writing an unrelated file on the line, stays allowed. This does not resolve globs,
  equivalent absolute/relative names, changed working directories or copies through cp/mv/dd; those same-line forms
  remain limits of the signing check, and other path checks still apply.
  **Known over-denial:** a heredoc directly into a runner with a script operand, such as `python3 tools/gen.py <<EOF`,
  is still denied even when the heredoc is only data. Feed the data through a file or through a separate producer.
- **L4 — earlier state:** aliases, functions, exported variables and rc files may persist if the harness reuses a shell.
  The [OpenCode adapter](../adapters/opencode/index.ts) forwards tool calls; it does not launch their shells or prove
  whether OpenCode reuses them. No shell-persistence guarantee is assumed. Git config written earlier by code the core
  could not read can also persist. The existing `tool-before.broad-unknown-bare-variable` vector pins inherited eval.
  `git remote add --mirror=fetch self .` may configure a glob destination for a later fetch; vector
  `tool-before.limit-sign-remote-mirror` pins this limit.
- **L5 — hidden interpreter names:** code can build names with `chr()`, base64 or reflection, or load code from files or
  the network. Inline code can also read further code from stdin, such as `python3 -c 'exec(input())'` after a pipe.
  A program name built by substitution, such as `$(printf adlc-nex)t approve`, may show no reserved marker. Vectors
  `tool-before.limit-sign-inline-built-name`, `tool-before.limit-sign-inline-stdin` and
  `tool-before.limit-sign-substitution-name` pin these limits.
- **L6 — unlisted wrappers:** `find -exec`, `watch`, `setsid`, `flock`, `npx`/`bunx`, `ssh localhost`, `su -c`,
  `git rebase -x` and `cargo run -- approve` can run other programs. Unlisted interpreters include `tclsh`, `expect`,
  `julia`, `irb`, `py` and version-suffixed names such as `bash5`. They remain follow-up work. Vector
  `tool-before.limit-sign-unlisted-wrapper` pins setsid; the `tool-before.limit-sign-unlisted-<name>` vectors pin
  those six interpreters.
  **External time options:** options beyond `-p` and `--`, such as `\time -o log adlc-next approve`, can hide the
  wrapped program. Vector `tool-before.limit-sign-time-output-option` pins this limit.
  **Unmapped inline forms:** fish `-C`/`--init-command`, shell options between `-c` and its code (`bash -c -e …` or
  `bash -co pipefail …`), and flags between `deno eval` and its code stay outside the flag map. Vectors
  `tool-before.limit-sign-fish-init-short`, `-fish-init-long`, `-shell-options-after-c`, `-shell-c-valued-option` and
  `-deno-eval-options` pin these limits (all share the `tool-before.limit-sign` prefix).
- **L7 — direct key use:** `ssh-keygen -Y sign` or `gpg --detach-sign` can use the key and supply a signature for a
  commit object. Ref-writer checks do not stop the key use itself.
- **L8 — short Windows names:** 8.3 program names such as `ADLC-N~1.EXE` remain outside name matching (issues #56/#89).
- **L9 — non-argv arrays:** `args`, `argv`, `arguments`, `params` and `parameters` arrays are read as one argv to preserve literal printed
  arguments. A tool that instead executes each element as a whole command string is outside that mapping. Vector
  `tool-before.limit-sign-argv-command-string` pins this limit.
- **L10 — argument names outside the map:** unknown tools can carry command text or arguments under other names, such
  as `payload`, `body`, `message`, `chars` or `flags`. Those values are not interpreted as commands. Vector
  `tool-before.limit-sign-unmapped-key` pins command text under `payload`.
- **L11 — harness server reach (proposed, #276):** the agent's shell can hold the harness server's address and
  password (OpenCode puts `OPENCODE_SERVER_PASSWORD` in its environment), and the harness's own client can find the
  server without them. A request built from parts the check cannot read, a script file, or an earlier process can
  answer the chat approval prompt. Vectors `tool-before.sign-reply-*` pin the forms the check reads.

The limit vectors live in [tool-before.jsonl](../conformance/vectors/path-rules/tool-before.jsonl). A signing key that
needs a person's touch or a passphrase for each signature is the only close for these runtime limits.
Git config that moves hooks, such as `core.hooksPath`, is not read in broad steps.

| Duty | Request to the core | The core answers |
|---|---|---|
| Expose the agent actions as one tool | `start`, `next`, `done`, `answer`, `confirm` | A step packet, confirmation prompt or refusal |
| Ask before every tool call, subagents' calls included | `tool-before` with the tool name and its raw arguments | `allow` or `deny` with a reason and the next action |
| Report that a turn ended | `turn-ended` | A nudge text, or nothing |
| Supply the command text | `command` | The text of `/adlc-next` |
| Forward completed questions and rendered pages (proposed, #276, #532) | `adlc-next approve --chat` with the session, tool, arguments and result | Text that replaces the tool result, or `null` |

- A `command` reply includes `request` only when its arguments start a run, not for empty or whitespace-only
  arguments, `bug-report`, or settings. It preserves the arguments word for word, without trimming. The adapter
  saves it per session and overrides the next `start` request with that text, even if the agent omits the field.
  A command without `request` clears the session's saved text. A successful `start` or a `run-open` refusal
  consumes it; any other refused start keeps it for a retry.
- The core, not the adapter, knows which argument of which tool is a path. It checks paths, not content (**decided**,
  spike 4: a content match gave a false block). Shell commands and patches are parsed by the core.
  OpenCode's `write`, `edit` and `multiedit` name their file under `filePath` or `path`; a present key must be a string,
  and two keys must name the same text, or the call is denied.
- **Proposed (#15).** `gh pr view`, `list`, `status`, `diff` and `checks` have no known local writes in any step.
  Only the `pull-request` step also recognizes `create`, description/title-only `edit`, and `reopen`. `edit` accepts
  only long title and body options; instructions always use inline text.
  `pr` must be the first argument. Leading options or environment assignments, editor/browser flags (`-e`, `--editor`,
  `-w`, `--web`) and all other `gh` commands stay unknown. This includes `ready`, `comment`, `merge`, `checkout`, `api`
  and `close`. Narrow or frozen steps deny unknown commands; the existing broad-step rule remains unchanged.
   Redirects still get normal path checks. Planning's separate shell restriction still applies, apart from the scoped
   commit forms above.
- A broad step has a `mayWrite` pattern that matches every path and no frozen files. It may write only inside the
  worktree; writes outside the repository never pass. Unknown shell commands stay allowed in a broad step unless their
  text, including quoted text, contains a link command (`ln`, `link`, `mklink`, `ditto`, `cp -s`/`-l`, or a visible symlink call),
  a `..` path segment, an absolute path outside the worktree, a path that starts with `~`, `$HOME`, or a variable followed
  by a `/`, or a path whose literal or glob-matched segments follow an existing link outside the worktree.
  `${HOME}` also starts a home path. Other named variables (`$NAME` or `${NAME…}`, including parameter operators) start
  a path when immediately followed by `/` or `\`; a bare variable argument, such as `eval "$SCRIPT"`, stays allowed.
  The value after a parameter operator (`-`, `=`, `+`, `?`, with or without `:`, or `/`) in `${NAME…}` or `${N…}` gets
  the same path checks, so `${1:-/tmp/x}` is denied. An indirect `!` prefix and an array subscript do not hide that value.
  For `/`, `//`, `/#` and `/%`, the replacement after the pattern's closing `/` gets checked.
  An ANSI-C `$'…'` word is denied rather than decoded when an escape can produce a path character: octal `\NNN`,
  `\x`, `\u`, `\U`, `\c` and `\\`. Other escapes, such as `\n` and `\t`, stay allowed, as in runner words.
  The next action is "Write the path out without `$'…'` escapes." If tokenisation fails, a visible `$'` followed later
  by a `\` still counts as an ANSI-C risk; unrelated parse errors keep their ordinary checks.
  Dollar-prefixed quote segments without escapes join like ordinary quotes, so `touch $'/'tmp/x` is denied.
  Glued short-option values and values after `=` or `:` get the same path checks, except that `://` stays part of a URL.
  Comma-separated brace alternatives are expanded within the shared scan budget and each result gets the same path and
  disk checks. Braces do not hide command separators or quoted code. Lone `{` and `}` separate commands. Adjacent quoted
  word segments are checked joined too. Words made only of `/` characters and `~` followed by a digit are not home or
  absolute path risks; ordinary disk checks still apply to paths starting with `~` and a digit.
  The scan follows literal `cd` and `pushd` targets and keeps earlier folders as possible working directories. After a
  non-literal directory change, relative paths with a separator are denied. A `cd` with no folder, or only options, goes
  to the home folder and is denied, including through `builtin` or with redirects. Redirect targets and descriptor
  numbers or `{name}` descriptors do not supply a folder. `>&`, `&>` and `&>>` stay part of redirects, not command
  boundaries. `cd -` and an empty folder name are denied as unknown folders.
  Glob scans conservatively match intermediate path segments on disk; a final glob
  segment is not expanded. Recursive `**` segments walk directories without following
  links and check every link they find. Missing folders need no walk. Scans share a limit of 1,024 directory entries and
  expansion candidates per call; calls over that limit or with more than 32 possible working directories are denied.
  `?` is widened to `*`. From the first `[` to the end of a path segment, the whole suffix is widened to `*`, so a leading
  `]` or a POSIX class cannot hide a match.
  Unreadable paths are denied too.
  `link` and `ditto` are commands only in command position, including after command wrappers or at the start of a quoted
  `-c` string. Shell control words, negation and command wrappers keep command position. Wrapper option values do too:
  `xcrun`'s `-sdk`/`--sdk` and `-toolchain`/`--toolchain`, `nice -n`/`--adjustment`, `timeout -s`/`--signal`,
  `-k`/`--kill-after` and its duration, `env -u`/`--unset` and `-C`/`--chdir`, and `exec -a`.
  For `sudo`, these are `-u`/`--user`, `-g`/`--group`, `-C`/`--close-from`, `-D`/`--chdir`, `-h`/`--host`,
  `-p`/`--prompt`, `-U`/`--other-user`, `-r`/`--role` and `-t`/`--type`. For `xargs`, these are `-n`/`--max-args`,
  `-L`/`--max-lines`, `-P`/`--max-procs`, `-I`/`--replace`, `-d`/`--delimiter`, `-E`/`--eof`,
  `-s`/`--max-chars` and `-a`/`--arg-file`. `env -S` supplies the command, not a value to skip.
  `find`, `gfind` and `bfs` give the word after each `-exec`, `-execdir`, `-ok` and `-okdir` command position,
  including after an earlier action ends with `\;` or `+`. Plain arguments such as `make link` and `make -ok link` stay allowed.
  A `cp` reached through `env`, `nice`, `command`, `sudo`, `xcrun`, `timeout`, `nohup`, `exec`, `time`, `xargs`
  or a find action is denied when it has recursive or link-copy options: `-r`, `-R`, `-a`, `--recursive`, `--archive`,
  `-P`, `-d`, `-l`, `-s`, `--no-dereference`, `--preserve` with links, `--link` or `--symbolic-link`.
  A wrapped `mv` is denied too. `command -v cp` and `command -V mv` stay allowed.
  The next action is "Run cp or mv on its own line, without a wrapper, so the core can check the links it copies."
  Plain copies and moves on their own line get the ordinary path and carried-link checks. A line with an unknown command
  gets only the broad text scan, except for the `git -C` folder check below. Copy link-option checks stop at the next
  command separator.
  A workdir outside the worktree is also denied. Only `/dev/null`, `/dev/stdout` and `/dev/stderr` are exempt from the
  absolute-path check; temp folders are not. `$1` and `$?` are not named variables, and `HEAD..main` is not a path segment
  named `..`. The next action is "Run the commands separately, or without bash -c." Narrow steps, frozen files and
  unknown non-shell tools keep their existing rules (**decided**, issues #54 and #89).
- `.git` at the root and every path below it are frozen in every step. Runner words and broad-scan words that name a
  path there are denied. An unquoted, unescaped glob in the root path segment that can match `.git` is denied too,
  without needing it on disk. Such globs normally need a leading dot. Broad scans deny a line containing `dotglob` or
  assigning or exporting `GLOBIGNORE`, because these can make `*` include `.git`.
  `?` and bracket suffixes are conservatively widened as in disk scans.
  Case and trailing-dot or space spellings get the same check. This does not make a broad step
  narrow. Git still writes there through its own commands (**decided**, issue #89).
- A known runner (`cargo`, `npm`/`pnpm`/`yarn` `test` or `run`, `go test`, `pytest`) writes through its
  own code, so the core finds no targets for it. In every step, each word of the runner command gets the path checks
  of the broad-step bullet above: `..` segments, absolute paths outside the worktree, `~`, `$HOME` or variable paths,
  glued, `=` and `:` values, braces, and existing links on disk. This includes leading `NAME=value` words and words
  after `--`, but not the executable word itself. Only leading `NAME=value` values and Cargo `--config` values are
  split on whitespace and quotes; glued short-option values in each piece get checked too. Other words stay whole.
  Quote-stripped, backslash-removed, and `$'…'`/`$"…"` spellings are checked too. A backslash inside a Cargo `--config`
  value is denied rather than decoded. ANSI-C words get the same path-character escape rule and next action as broad scans.
  A named variable anywhere in a runner word or leading assignment value is denied (`$TMPDIR`, `${TMPDIR:-/x}`).
  Every `${…}` expression is denied except plain `${digits}` and `${?}`. `$1` and `$?` stay allowed.
  A final glob segment in a runner word is matched on disk too. Only unquoted, unescaped wildcard characters expand
  in runner disk scans and the `.git` glob check. Quoted or escaped patterns keep their literal path checks.
  `cargo` with `install`, `binstall`, `uninstall`, `login`, `logout`, `publish`, `owner` or `yank` is not a runner. The subcommand is
  the first word after `+toolchain` and the leading options. `-C`, `-Z`, `--config` and `--color` take the next word.
  All runners and their possible folders share one scan budget per call.
  Each folder the runner may run from, after a literal `cd`, must be inside the worktree and outside `.git`. Link-command
  names and `CDPATH` words are not checked in runner words, so `cargo test symlink` stays allowed. Visible program
  arguments count too: `cargo run -- ../x` is denied. In Go runner words, a segment spelled exactly `...` is a package
  wildcard exempt only from the dots-only check; every other path and disk check still applies to the word.
  The next action is "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`."
  For a variable denial, it is "Write the variable's value out in the command, such as `--target-dir target/other`."
  Config-file options, inherited environment values, and encoded separators such as `CARGO_ENCODED_RUSTFLAGS`'s
  0x1F remain known gaps (**decided**, issues #58 and #89).
- **Proposed (#423).** In `review` and `second-opinion`, a shell call may also run a listed command. The list includes
  `test.command`, every `test.scopes` command, and the static check commands of every built-in pack, selected by
  the same base and working-tree rule as the static check step (§11.1). A lint check is listed only if `staticChecks`
  overrides it. The call must be one simple command whose words, after quote removal, equal the listed command's
  words, including any leading `NAME=value` words. It must have no chaining, pipes, redirects, substitutions or
  `cd`, and its working directory must resolve to the repository root. In a static check, `{files}` matches one
  or more words, each a relative path
  to an existing file inside the worktree. It must not start with `-`, `@` or `+`, have a `..` segment, or be under
  `.git`.
  The file must not be frozen, writable by the step, or harness-owned. A hard link to a frozen file is a known gap:
  `{files}` can still match the link. A listed command then gets the known-runner path checks. The list uses only
  readable config that matches the run's frozen record. With no frozen config, nothing is listed. A command that
  does not split is not listed. A listed command is only as safe as the config, scripts and other files it reads.
  The verifier runs it through the harness shell, not through the core's isolated run.
- A redirect on `cd` is checked from the folder the shell was in before the change, because the shell opens the
  redirect first (**decided**, issue #52).
- `CDPATH` can move a relative `cd`. When a line assigns `CDPATH`, including through `printf -v CDPATH` or
  `printf -vCDPATH`, a `cd` to a relative folder is denied in every step, unless the folder is `.`, `..`, or starts
  with `./` or `../`. A non-literal `printf -v` variable name also counts as setting `CDPATH`: this includes variables,
  dollar-prefixed quotes, globs and command substitutions, with either spelling of `-v`. An unreadable command with
  such a name is denied too. A plain literal name other than `CDPATH` does not count; a format or value containing
  `CDPATH` does not set it. In broad steps, any `CDPATH` word in an unknown command is denied.
  When the root is on disk, a `cd` to such a relative folder that does not exist there is also denied in every step.
  The only exception is an earlier plain `mkdir`, optionally with `-p`, whose operand resolves to exactly the cd
  folder from its working folder. Every command from that mkdir to the cd must be joined by `&&`; a mkdir after
  `||`, `&` or `|` does not qualify. A parent, child, redirect or other write target does not count. Unknown programs
  do not exempt a later cd. Write the cd target as `./folder`, using the actual folder name, or run the commands
  separately so the core can check the folder. A `CDPATH` from the harness's environment that matches a folder name
  that also exists in the worktree is a known gap (**decided**, issue #53).
- Copy and move commands that keep links, including `cp -l` and `cp --link`, can put an existing link at a new place.
  Hard-link copies always get these carried-link checks, regardless of `-L`, `-H` or `--dereference`; this covers tools
  that keep the symlink and conservatively checks tools that hard-link its target instead.
  A recursive hard-link copy also gets the folder-transfer checks on each source folder. A write through a new name
  changes the original file. The core reads a carried source through both the logical and the physical `cd` folder.
  Only the `cd` folder is folded as text; the source operand is read on disk as written.
  Only relative operands need the logical `cd` folder. Absolute `cd` folders may spell the repository root through a
  symlink. The core reads that spelling through its longest existing prefix. If a root alias still cannot be placed
  inside the root, it denies the call with the next action "Spell the cd folder from the repository root."
  Other outside `cd` folders keep the physical read and the ordinary path checks. Absolute operands do not depend on
  the `cd` folder.
  `mklink` reads `\` in quoted paths as a separator, so a relative symbolic target starts at the link's folder.
  Hard links made with `ln` (without `-s`), `link` or `mklink /H` get the same carried-link checks, regardless of `-L`,
  `-P`, `--logical` or `--physical`. `ln` follows a source link by default on some hosts and not on others.
  A relative target is read again from the new place's folder. With `cp --parents`, the place keeps the source path
  under the destination folder, not just its basename; leading `./` is removed. Sources with `..` segments or absolute
  paths are denied for this form. The core reads every carried link, including links inside a copied folder. These
  carried-link scans share one budget of 1,024 entries per call, separate from the unknown-command scan above. The core
  checks each carried link like an `ln -s` link made there. A write through that place in the same call is denied with
  the next action "Run the commands separately: copy or move the link in one command, then write through it in the next,
  so the core can follow the link." Archives stay unknown commands (**decided**, issue #51, issue #69, issue #89).
- Git commands may use literal `-C <folder>` before the subcommand, including repeated `-C` options. A relative folder
  is resolved from the previous one; an absolute folder replaces it, and an empty folder changes nothing.
  `-P`, `--no-pager` and `--no-optional-locks` are also
  recognized before the subcommand. Attached `-Cfolder`, `-c` and other global options stay unknown, apart from the
  existing scoped commit forms. The shell opens redirects in its own folder, not Git's `-C` folder.
  Known read-only Git commands can read from another directory, including outside the worktree. Their redirects still
  get normal write checks. Git can run programs from its configuration, so this read classification is not a sandbox.
  For `git rm`, `mv`, `restore` and `checkout`, every `-C` folder must resolve inside the worktree, outside its `.git`
  folder and any nested or bare repository. When the root exists on disk, each folder must also exist and be readable.
  If an earlier command in the line has known writes, runs a known runner, or is unknown, these `-C` write commands are
  denied: the earlier command could change the selected repository after the check. This denial also applies when a
  later command is unknown, including in broad steps. A `-C` writer is also denied when a pipeline or background `&&`/`||`
  list may run another writer or unknown command concurrently, in either order. Read-only companions stay allowed.
  If shell analysis cannot parse or classify the whole line, and a literal or opaque view shows a recognized `git -C`
  writer, the call is denied even in broad steps. Run the Git command separately.
  On Windows roots, a `-C` folder beginning with `/` or `\` without a drive is denied; use a drive-qualified or
  relative path. For the personal-settings scan, even without an open run, a whole-worktree Git operation in another
  or uncertain repository is conservatively treated as a possible write to the settings file. A named `git -C` write
  whose folder is outside the worktree, missing, unreadable, or inside a nested or bare repository is treated the same
  way, even if its named target differs from the settings file. A prior or concurrent writer or unknown command with a
  `git -C` writer, an unreadable line containing one, or an ambiguous Windows folder, also makes that scan conservative.
  These checks may deny a command that would not actually touch the settings file.
- `git restore` and `git checkout` may bring back a committed link at each path they name, or below it. A glob pathspec
  counts from its folder before the first glob segment, including backslash escapes (`\`) as well as `*`, `?` and `[`;
  a `..` segment after a glob or leading `:` pathspec magic counts as the whole worktree. `git checkout` with one operand
  and no `--`, or with no pathspec after removing the ref before `--`, counts as the whole worktree, even after `cd`.
  The `-b`, `-B`, `--orphan`
  and `--detach` forms without a start point are exempt from the no-pathspec rule unless forced by `-f` (including short
  option clusters) or `--force` (including unique prefixes); `--no-force` clears force. A start point still counts as an
  operand. `git restore -p`/`--patch` with no pathspec also counts as the whole worktree. Plain `git restore` and
  `git restore --worktree` with no pathspec keep their existing checks; git rejects them without writing files.
  A write, redirect, move or copy at or below such a place in another command of the same call is denied, in
  every command order. The restore's own path operands are exempt; its redirects
  are not. The next action is "Run the commands separately: restore or check out in one command, then write in the next,
  so the core can follow any link it brings back." Values of `-s`/`--source` and the checkout ref before `--` are not paths.
  Long options accept unique prefixes from each command's option list, and their values are not paths. Ambiguous or
  unknown long options make the command unknown, as does `--pathspec-from-file` (including its unique prefixes).
  Unknown commands in broad steps still get the text scan above. `git switch` and other worktree-changing git commands
  stay unknown commands (**decided**, issue #50).
- A recursive copy (`cp -r`, `-R`, `-a`) of a folder, or a folder move, writes its destination folder and everything below
  it. A folder move also removes everything below its source. The core reads whether each source is a folder. Copy options
  `-L`, `-H` and `--dereference` follow source symlinks for this check; the last dereference option wins, and `-P` keeps
  the link instead. A move renames the link without following it. A source ending in `/.` or `/` also counts as a folder.
  Known files and links not followed get plain path checks. A missing source without a folder ending stays a file only
  when no earlier command is in the line; otherwise it stays a possible folder, since an earlier command could create
  it. This can deny a safe move into a folder beside frozen files, or a copy or move to a new name after an earlier
  command; run the commands separately.
  A file copy or move writes the destination entry. When the destination is a folder on disk, following links, and `-T`
  is not given, it also writes `<destination>/<source name>` for each source, and that path gets the ordinary checks.
  `install` follows the file rule of `cp`. The core reads whether each source and destination is a folder through both
  the logical and the physical `cd` folder, keeping the operand itself as written for the disk check.
  A missing destination counts as a possible folder when an earlier command other than `cd` is in the line.
  `cd` does not count for the destination rule, but still counts for the source rule.
  A destination that is a file, or a missing destination in a line with no earlier command, keeps the plain check,
  as does a call without a real root. An unreadable destination is denied. An unreadable source is denied. Without a
  real repository root, sources not known to be files keep the conservative folder checks.
  Any word starting with `-` after the first operand, including `--`, is read both as an option and as an operand,
  and makes a copy or move conservative, since some hosts stop reading options at the first operand.
  The core denies a folder transfer when a frozen pattern could match the folder or a path below it, or when `mayWrite`
  does not cover every path below it. A single folder source counts as copied to the destination itself and into it.
  A source ending in `/.` or `/`, and `-T`, put the contents in the destination itself. To copy a folder next to frozen
  files, name the new folder in full, such as
  `cp -r src/a tests/unit/a` (**decided**, issues #55, #74 and #89).
- A recursive removal (`rm` with `-r`, `-R` in any short-option cluster, or a prefix of `--recursive`; `git rm -r`)
  removes the folder and everything below it. The core denies it when a frozen pattern could match the folder or a
  path below it, or when `mayWrite` does not cover every path below it. The core reads whether each operand is a folder,
  as for a folder transfer; a known file or link gets the plain check. `.` and the root count too. A `git rm` glob
  pathspec counts from its folder before the first glob segment; a `..` segment after a glob or leading `:` magic counts
  as the whole worktree. Recursive `git rm` operands with `..` get subtree checks without asking the disk whether they
  are folders. Its known long options accept unique prefixes and `--no-` forms.
  `git rm` with `--pathspec-from-file` or an unknown long option is an unknown command. `rmdir` removes only empty
  folders and keeps the plain check. A `git checkout` or `git restore` place, and the whole worktree when the #50 bullet
  counts it, may overwrite every path below it. The core denies it when a frozen pattern could match at or below the
  place. For the whole worktree, it also denies when `mayWrite` does not match every path.
  A glob place of `git restore` or `git checkout`, and a named place that is a folder on disk, are also denied when
  `mayWrite` does not cover every path below them. Without a real root, a named place keeps the plain check.
  A glob restore needs `mayWrite` to cover every path below the folder before its first glob, because git also matches
  the pathspec as literal text; name the files instead.
  Index-only forms (`--staged`, `--cached`) get the same checks. Removal and restore subtree checks ignore redundant
  frozen ancestors; restores also ignore frozen `.git` paths, without changing plain target checks.
  Git commands with `GIT_*` assignments, including
  through `env` or an earlier export or assignment in the same line, are denied (**decided**, issue #89).
- On Windows, a name with trailing dots or spaces is the same file as the name without them. On every host, the core
  checks each path part with its trailing dots and spaces removed, as well as the part as written. A frozen pattern or a
  link made in the same call that matches either spelling denies the write. Both spellings must be allowed for the step.
  A written path part made only of dots and spaces, other than `.` and `..`, is denied. A frozen pattern with such a part
  keeps its spelling as written. This can deny a Unix name such as `a.` next to a frozen `a`. The fold is text-only: the
  extra spelling is checked against frozen patterns and links made in the same call, not against existing links on disk.
  With a Windows root, a drive-relative path (`C:tests`, `C:..\x`, `D:x`) is denied in every check, because the core does
  not know each drive's current folder. A second colon after `X:` makes it ordinary text, so `cargo test a::b` stays allowed.
  With a Windows root, frozen patterns match a path in any ASCII case; `mayWrite` keeps its case.
  A root on a case-insensitive file system, such as the macOS default, folds ASCII letter case the same way.
  Other Unicode case and normalisation differences are not folded; the gate's frozen-file check still covers them.
  Any unquoted `\` escape in a shell command is denied on a Windows root, because bash and cmd read it differently.
  Quoted `\` paths and `\` followed by LF stay allowed. Only LF continues a line; with CRLF, bash escapes the CR and
  starts a new command after LF. If tokenisation fails, any visible `\` not followed by LF still triggers this rule.
  The next action is "Quote the word that holds `\`, such as `';'`, or write paths with `/`."
  On a Windows host, the core does not follow existing links on disk at all; this is a known gap. Short 8.3 names and
  alternate data streams (`name::$DATA`) are known gaps too (**decided**, issues #56 and #89).
- Path rules are a guardrail against mistakes, not a sandbox. They do not inspect code run by a command or infer paths
  returned by command substitution (`$(...)`) or `mktemp`.
  Accepted limits (**decided**, issue #89):
  - A recursive delete that does not name `.git`, such as `find . -delete`, is not seen by a scan.
  - Runner and broad-scan words that only name `.git`, such as `--exclude=.git` or `--ignore=.git`, are denied too;
    leave them out.
  - Runner variables that are not paths (`PATH=$PATH:…`, `--features $F`) and single-quoted variables are denied too.
  - A folder copy into the worktree root is denied in a broad step, because the root holds `.git`.
  - Other cargo plugins are runners.
  - Broad disk scans still check quoted patterns. For example, a quoted `src/**/*.ts` is denied when a matching folder
    holds an outside link. This keeps the existing broad-scan rule; runner scans do not expand quoted patterns.
  - A copy source counts as a written path, so `cp -r src dest` with `mayWrite: src/**, dest/**` is denied.
  - A frozen `dir/**` does not match `dir` itself. Real runs also freeze the folders of frozen files.
  - A copy destination that is a file keeps the plain check, even when an earlier command could replace it with a folder.
  - Runner options that name a folder holding frozen files, such as `pytest --basetemp=tests`, are not read. The freeze
    check reports a changed frozen file when the step is done.
  - Broad scans do not expand a final glob segment, such as `python3 gen.py o*`.
  - Runner and broad-scan words are not compared with places that a `git restore` or `git checkout` in the same line may
    bring back as a link.
  - A named restore place that is missing on disk keeps the plain `mayWrite` check, even when git brings back a folder there.
  - Links inside a hard-link source folder get carried-link checks, not hard-link source checks. Real runs also freeze
    the folders of frozen files, so the carried-link check denies a link to such a folder.
  - Broad scans do not see links carried by `rsync`, `tar` or other archive tools in the same call.
  - Apart from unquoted `\`, the core reads cmd and PowerShell syntax (`%VAR%`, `^`) as bash.
  - The Windows unquoted `\` rule also denies shell reads such as `cat src\a.rs`. Quote the path or use `/`.
  - On Windows roots, `\*`, `\n` and `\` before a letter stay denied, even in a search pattern such as `find . -name \*.rs`.
    Shell syntax escapes such as `\;`, `\|` and `\ ` are denied too; quote the word.
  - Lookup-only `xcrun --find` and `xcrun -f` keep command position too, so `xcrun --find ditto` and `xcrun -f link` are denied.
  - Wrappers not on the list, such as `stdbuf`, `doas`, `chroot` and `arch`, do not keep command position in broad scans.
  - Broad scans do not run the carried-link check on a plain `cp` or `mv` in a line that also has an unknown command,
    such as `make && cp -a src/a/b top && echo hi > top/up/x`.
  - A move through a wrapper or find action is denied, because it moves links as they are.
  - ANSI-C escapes inside `bash -c`, `eval`, backticks or `$(…)` text are not decoded. The guardrail does not inspect code
    run by a command.
  - Unix roots compare frozen paths in the case written; disk roots canonicalize existing paths.

  Isolation needs an OS sandbox, a later design point (**decided**).
- A nudge goes only to the session that owns the run, at most three times per try at a step, then the handover of
  §7.2. A refused `done` that counts as a flail (§7.2) starts a new count; a refusal that does not count, such as a
  first planning `uncommitted-changes` refusal, keeps it. On resume the core adopts the new session. Every holder, its
  recorded ancestors, and their subagents stay guarded [until the run finishes or stops](#71-for-people).
  Ancestors learned later count too. The guard checks every distinct open run that any session in the caller's whole
  parent chain belongs to. All must allow the call; the first denial supplies the reason and next action. With several
  runs, a denial names the run that denied it. A loop or more than 32 parent links denies the call.
- "A turn ended" is a capability, not an event name. The adapter maps it per harness version (**decided**, spike 4:
  OpenCode lists an idle event and never emits it).
  **Proposed (#312).** If a discovered run vanishes or cannot be loaded, `turn-ended` returns nothing.
  A `turn-ended` reply may include `wakeAfterMs`, the remaining wait for the earliest eligible planning question.
  The adapter calls `turn-ended` with `wake: true` after that interval, with no policy of its own.
  A scheduled wake never falls through to ordinary step nudges or uses their budget, including after an owner answer.
  Away-off or irrelevant requests keep the normal silent or step-nudge behaviour, including with unreadable settings;
  **Proposed (#375):** unreadable settings with a relevant planning question are reported as an away failure.
  When the core takes an away
  answer, `nudge` lists the answers and asks the agent to call `next`. This nudge does not use the three-nudge budget.
- **When the core cannot start or fails, known reads pass.** As an exception to the rule that the adapter holds no
  logic, the OpenCode adapter finds the Git common directory and reads only the status in `state.json` for
  ticket-id run entries there. It needs this check because the core is down. It starts at the real path of
  `ctx.location.directory` (the core's working directory), not at each session's folder. If `GIT_DIR` or
  `GIT_COMMON_DIR` is set, it blocks other tools rather than guessing which Git directory the core would use.
  It does not read `GIT_CEILING_DIRECTORIES`. A run's status is `open`, `finished`, or `stopped`; anything other
  than `finished` or `stopped` blocks other tools, as does an unreadable ticket-id entry or state. An unresolved
  project path or `.git` entry, or an unreadable runs directory, also blocks them. **Proposed (#510).** The adapter
  also reads the checkout's branch from `HEAD`, each run's branch and session members, recorded parent links, and the
  harness's session parents. A run on this branch blocks other tools. A run on another branch also blocks them when
  the caller's session chain intersects a run member's chain. A detached or unreadable `HEAD`, missing branch or
  session, invalid state, unreadable parent, disagreement between recorded and harness parents, or an invalid or
  looping session chain blocks rather than guessing. A run proven unrelated does not block. Otherwise those tools pass,
  with one repair notice per session per outage. The `adlc_next` tool and `/adlc-next` commands still need the core.
  The adapter retries on a later call, at least five seconds after the failure (**decided**, #367).
- **Proposed (#276).** `approvalPrompt` means the adapter gives every completed `question` call, with its arguments
  and answers, to `adlc-next approve --chat`, and replaces the tool result with the returned text. A harness without
  a question prompt that only the person's client answers does not report it; its runs keep the terminal path. In
  OpenCode 2.3.0 a plugin cannot create a form, and a permission request can be answered by auto-accept modes, so
  the adapter uses the built-in `question` tool. The client shows the session as waiting for that form.

At `start` the adapter reports the harness's **capabilities**: `toolHook`, `subagents`, `modelPerDispatch`, `turnEnded`,
`questions`, `notifications`, `commandExpansion`, `approvalPrompt`, `approvalPage`, `confirmPrompt`, `usage`.
A run on a harness that lacks one still runs. The adapter does not report `innerToolHooks`; the planning-step Code Mode
restriction above remains in force.
**Proposed (#502).** `questions` means the harness has a `question` form that only the person's client answers;
the core then offers `questionPrompt` (§7.2). The certificate lists
what was missing, and a policy can require capabilities where the gate enforces (**decided**).

**Proposed (#365).** `usage` reports raw harness usage for a session belonging to the run, including a child whose
parent chain reaches a run holder. Late reports for finished runs are accepted. Unrelated sessions are refused. The
operation carries `session`, `parentSession` (or null), `source: opencode`, `semantics: opencode-v2`, a `dispatch`
(or null), and `messages`. A dispatch has `call`, `agent`, `model`, `startedAt` in Unix milliseconds, and
`briefSha256` of the exact prompt; it does not carry the prompt. The adapter captures `startedAt` in the subagent
before-hook. Older reports may omit it. Each assistant message carries `id`, `model`, `agent`, `time`, `finish`, `error`, `tokens`, and
`cost` as exposed by the harness. The adapter sends new or changed messages after a successful turn and an empty
message list when a subagent returns a child id. It sends messages in batches of at most 200 and remembers each batch
after any core reply, including a refusal; a transport failure remains retryable. The core skips invalid messages and
returns their count in `skipped` and their indexes and reasons in `skipReasons`, while retaining valid messages. It caps `usage.jsonl` at 16 MiB; a full
file refuses `usage-file-full` and marks the harness summary incomplete with that reason. Messages created more than
ten minutes after a recorded run finish are refused. The core appends records to `usage.jsonl` and keeps the last record
per source, session and message or dispatch call on read. One dispatch claims all its session's messages. For several
dispatches, each message matches the latest dispatch started at or before its creation, or the earliest dispatch if it
predates them all. If `startedAt` is absent, receipt time is used instead. A message is complete when its completion time, finish or
error is present. Missing fields carry `not-exposed` or `message-incomplete`; zero cost reported with tokens stays
unknown with `zero-cost-reported` and retains the raw value. OpenCode input excludes cache reads and writes; the
relation of reasoning to output is unknown. The core assigns steps by message creation time and roles by holder,
brief digest or unique model match; unmatched or ambiguous dispatches have an unknown role. Messages outside the run
are excluded from totals.

**Session titles (#520).** Replies to `start`, `next`, `done`, `answer`, `status` and `turn-ended` can carry
`sessionTitle` only for the root session. `start` sets it. When `next` resumes the run from a different
session whose recorded parent chain does not reach any run member, that session becomes the root. A child
inside the run never becomes the root. `why` never carries a title. Old runs without a root and real runs
with unreadable personal settings do not get title updates. The adapter remembers the last title in memory
and, when available, plugin storage. It replaces any existing title on its first write and skips unchanged
titles thereafter. It repairs at most one difference during the first 30 seconds, including a one-time check
at the end of that window, to account for the harness auto-title. Any later difference means a person
renamed the session, so the adapter stops writing to it. Title updates run in the background; failures do not
delay or change replies. The adapter does not rename child sessions. Worktree task names are not covered:
the plugin API has no way to set them.

**Proposed (#469).** `notifications` means the adapter shows a reply's `notification` with the harness's own
notifications; the OpenCode plugin API has none, so the OpenCode adapter reports `false` and the core notifies.

At `start` and `next`, the adapter may also report a top-level `harness` object, separate from boolean capabilities:

```json
{"harness":{"modelProvider":"bridge","modelBaseURL":"https://example.test/v1","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"}}
```

`modelNaming` is `provider-prefix` (`<modelProvider>/<gatewayModel>`, plus `#<effort>` when the dispatch has an effort)
or `gateway` (the gateway id unchanged).
Effort values must be a single word without whitespace, `#` or `/`.
`agents` lists harness agent names. `modelProvider`, `modelBaseURL` and `defaultAgent` are optional text or null;
a reported default must appear in `agents`. Names must be non-empty and contain no whitespace; a provider has no slash.
The adapter strips credentials, query and fragment from `modelBaseURL` before reporting it. The core drops a base that
carries credentials, a query or fragment, exceeds 2048 bytes, or is malformed or unsafe; it treats the base as unknown,
not a refusal. The core does not store the base: it records only whether a provider-prefix base matches the gateway with
a key available under the gateway settings when the report arrives. It omits `modelBaseURL` from new logged requests;
log lines written before this change are not rewritten. Unknown fields, bad types and invalid names refuse `bad-request`
with an action to fix the report. An absent report remains compatible with older adapters and run state, but dispatch
reports explicit `unmapped` actions to update the adapter. An older stored report with a base is treated as unmatched
until a new report arrives; the base is removed when the state is next saved.

The adapter owns these naming facts. The core applies the mapping in one place. It holds no provider name and never
puts a gateway id in `model` as a fallback. A missing provider for `provider-prefix` leaves `model` null and asks for
adapter configuration or a session model with a provider. Gateway-naming dispatches can use the catalogue fallback in
§7.4; provider-prefix dispatches may fall back only when the reported `modelBaseURL` matches the core's gateway base.
The base must use HTTPS, or loopback HTTP, without credentials, query or fragment. Scheme and host are compared without
case, default ports are dropped, trailing slashes are trimmed, and paths must match exactly. The OpenCode shim forwards
the session's `model.providerID`, falling back only when absent to the plugin option `modelProvider`, and the selected
provider's base URL stripped to origin and path. It reports `general` as its default agent. A new report on `next`
replaces the stored report and gateway decision, so an updated adapter can repair an open run.
An omitted report on `next` keeps both. This mapping does not check the harness's available-model list.

## 9. Statements and the certificate

### 9.1 Refs (**decided**: one ref per ticket; spike 3 tested the idea with other names)

| Ref | Points to |
|---|---|
| `refs/adlc/cert/<ticket id>` | A chain of commits, one per statement. Each commit holds `statement.json` and is itself signed (see 9.3). |
| `refs/adlc/reviewed/<ticket id>` | The reviewed commit, so it stays fetchable after a squash merge |
| `refs/adlc/evidence/<shard>/<ticket id>` | Raw evidence as content-addressed files |
| `refs/adlc/runs/<ticket id>` | The state of a run in progress, for resuming on another machine |

`<shard>` is the first two hex characters of the SHA-256 of the ticket id. A normal clone downloads none of these
(**decided**, spike 3).

### 9.2 A statement

An eval statement carries `"eval": true` immediately after `step` in its predicate, including the
closing certificate. Real statements omit it, preserving their bytes. Explicit `false` is not canonical.
A chain must be all eval or all real: append and chain checks refuse mixed chains. Older readers reject
the new field as noncanonical, failing closed. [Eval evidence tests](../crates/adlc-evidence/tests/eval.rs)
and `statements.eval-*` vectors cover this boundary.

**Proposed (#23).** The review statement lists one entry for every reviewer that ran in any round, sorted by id.
All six reviewers give six entries, including reviewers that do not run again after a fix.

The shape follows the in-toto statement format, so standard tools can read it (**decided**):

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{ "name": "change", "digest": { "gitCommit": "…", "gitTree": "…", "patchId": "…" } }],
  "predicateType": "<a URI the project controls>/statement/v1",
  "predicate": {
    "ticket": "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH",
    "step": "review",
    "result": "pass",
    "signals": ["behavior-change", "ui-change"],
    "reviewers": [{ "id": "correctness", "model": "…", "confirmed": 1, "dismissed": 0, "needsPerson": 0 }],
    "missingCapabilities": [],
    "evidence": [{ "name": "review-packet", "digest": "sha256:…" }],
    "tool": { "version": "…", "policy": "sha256:…" },
    "previous": "sha256:…",
    "time": "2026-11-12T03:19:09Z"
  }
}
```

- `result` is `pass`, `fail`, `needs-attention` or `not-run`. Only `not-run` carries `reason`, which must contain
  non-whitespace text.
- A statement has exactly one subject, named `change`. Its `gitCommit` and `gitTree` are lowercase hexadecimal object ids of
  40 or 64 characters. An optional `patchId` is a non-empty lowercase hexadecimal string. When an expected head digest is
  supplied, the subject must match it, including the presence or absence of `patchId`.
- `subject` ties the statement to the change. `patchId` is git's patch id of the diff between the merge base and the
  head, so that a clean rebase or merge of the base branch keeps the certificate valid, and only a hand-resolved conflict
  needs a review of the difference (**to verify**).
- Both patch-id modes omit only `.adlc/changes/<run>/<file>` for this run's safe ASCII letter/digit/hyphen ticket id:
  `ticket.json`, `spec.md`, `questions.json`, `mutation.json`, `review-verdicts.json`, `second-opinion-verdicts.json`,
  and `review-r<round>-<id>.json` for rounds 1 through 255 and ids `accessibility`, `contract`, `correctness`, `security`,
  `spec-diff`, `tests` and `second-opinion`. This is the `u8` round counter's range, which an owner's granted rounds
  can reach. Round numbers use canonical decimal, with no sign or leading zero. The shared finite exact set is in
  [`run_data.rs`](../crates/adlc-evidence/src/run_data.rs). Names match byte for byte, with case preserved.
  Any other name, such as `package.json`, `AGENTS.override.md` or `Spec.md`, counts.
  Both sides must be absent or mode `100644`, with no changed descendant path. All other paths and modes count.
  If any symlink in the head tree has an `.adlc` component in its own path or target, nothing is omitted.
  This check splits both paths on `/` and `\`, trims trailing dots and spaces from each component,
  and compares ASCII case-insensitively.
  If the head tree has a gitlink at any path, nothing is omitted.
  A change with nothing left after this exclusion has no patch id, so `verify` fails for every step that requires one.
- Run data is a record, not checked code. The common rule `run-data-reference` refuses a changed line outside
  `.adlc/` that names `.adlc/changes`, including paths split at path separators on one line (§11.3).
  It excludes lockfile, binary and generated names selected by the secret rules' excludes, plus all `.json` files.
  This includes `package.json` scripts, `tsconfig.json`, `.min.js`, `.min.css` and `.map` files. The name alone
  excludes a file, whatever its content. The exact globs are in the [common rules](../crates/adlc-lint/rules/common.json).
  An oversized file is refused only when an error text rule selects its type; non-lockfile JSON still qualifies
  through `secret-token-format`. Oversized files are not scanned by text rules. A pure rename gets no size finding
  only when every text rule selecting the new path also selected the source path, with its own test-file flag.
  Selection does not prove the base content was scanned. A rename to a newly selected type keeps the size finding.
  These limits do not change the patch-id checks.
  It cannot see a path assembled at run time or escaped or encoded text.
  It cannot see a name split inside a component, such as `"c", "hanges"`.
  It cannot see link spellings that only some filesystems fold, such as short names, stream suffixes or ignorable
  code points. Three kept limits are code under `.adlc/`, whole-folder reads at build time (such as an embed or
  glob that never names `changes`), and multi-line splits. A line rule cannot see them. Widening it to every
  `.adlc` mention would flag config reads and teach people to ignore the rule.
  It cannot see a reference, symlink or helper already on the base. A new helper under `.adlc/` raises
  `trust-root-change` under §5; a helper already on the base is a base problem.
  Adding a submodule through `.gitmodules` also raises `trust-root-change` (§5).
- The gate does not act on the spec title or Appendix, including `### Checks`. In the ticket, record-only fields are
  `title`, `request`, `scope`, `size`, `tests`, `links`, signal `from` and `reason`, and decision `question`, `by`,
  `specSection` and `noChange`. Schema-valid edits to these fields after certification do not fail `verify` on their
  own. Plan approval still covers the spec's human sections and decision `id` and `answer`; signals and steps still
  add required checks. The core's planning and freeze checks are separate.
- Stored statements use compact JSON in the field order shown, followed by exactly one newline. A `not-run` reason
  follows `result`. Unknown fields and a different byte encoding are refused.
- `previous` is `null` for the root statement. Each later statement names the SHA-256 of the preceding statement's
  exact stored bytes, including its newline. A closing statement (`certificate` or `minimal`) must be last.
- Kinds of statement: one per checked step that the gate needs (`plan-approval`, `test-first`, `base-proof` (**Proposed #324**), `build`, `static-checks`,
  `mutation`, `review`, `second-opinion`), then `certificate`, which closes the run. A change with no signal gets one
  statement of step `minimal` (**decided**).
- Cost, timings and model turns of each step are in the statement's evidence, not in the commit (**decided**).
- **Proposed (#202).** A `test-first`, `build` or `static-checks` statement with a selected scope has one `test-scope`
  evidence entry. Its digest pins scrubbed raw JSON with `command` and `paths`. The core rebuilds it from the verified
  frozen config and changed files, not a saved choice, and gives a notice naming the step and command. No selected
  scope means no entry or notice; statements for runs without scopes stay unchanged. Static-checks records the scope
  for its final checked tree, including when it reruns build after the tree changes. Post-review full builds and
  their static checks have no `test-scope` entry.
- A `static-checks` statement has one evidence entry named `replaced:<pack>/<check-id>` for each check that ran with a
  repository override or package script. Its digest pins scrubbed raw JSON evidence with `check` (`pack/check-id`) and
  `command` strings. The entry name contains no command. The core also gives a notice naming each replaced check.
  The core rebuilds this list from the verified frozen config, the run base and the working tree,
  using the same selection rule as the static-check step. The run-folder diagnostic record is not evidence input.
  Replacements do not change the result or produce a gate warning.
- **Proposed (#324).** `base-proof` has `base-proof` evidence (`adlc.base-proof/1`): `base`, `head`, `command`,
  `scope` (the command and selected paths, or null), `testPaths` (at most 200), `testPathCount`, `runA`, `runB`
  (command exit codes, or null when not run), optional `runC` (`{"base":<C1 exit>,"withTests":<C2 exit>}`, or null
  when not run), and `kind`: `test-report`, `no-test-report` or `no-tests-required`.
  It records a selected `test-scope` entry and notice by the same rule as test-first. Raw command output is not in
  this JSON. `base-proof` and `certificate` also carry matching `existing-work` evidence: the ticket's `existingWork`
  object plus `schema: "adlc.existing-work/1"`, scrubbed through the evidence writer. Every checked statement in
  these runs carries the `existing-work` signal. The [statement vectors](../conformance/vectors/evidence/statements.jsonl)
  pin `statements.base-proof` and `statements.existing-work-certificate`.
- **Proposed (#417).** When `test-first` proves the tests against the run's starting HEAD after `minimal`, its
  passing statement carries the same `base-proof` evidence. `base` is the starting HEAD. `head` is the `test-first`
  subject commit, not the commit saved at `minimal`. It supplies the overlaid tests. `runC` is null. The statement
  is still `test-first`, with its usual subject and freeze checks.

Signal-driven `start` requires a clean working tree before recording the run's starting HEAD. A dirty tree refuses
`uncommitted-changes` before any run folder is created; commit the changes, then call `start` again (§7.2).
No snapshot is taken. `minimal` requires a new committed change after that starting HEAD, so committing pre-start
work before retrying `start` cannot satisfy it. **Proposed (#324).** A run for existing work measures from the merge-base
and never takes the `minimal` path. Work brought back after start (for example by a stash pop or cherry-pick)
still counts as the run's change; the core cannot tell it apart. Run files left untracked by a stopped run (for example
under `.adlc/changes/<run>/`) count as changes; commit or remove them before start.

The core writes a checked-step or closing statement only from a clean working tree, including tracked changes and
untracked files. The start check uses the same rules. Plan-approval statements, not-run statements and
non-signal-driven step tables are exempt. Only committed `.gitignore` files in the superproject exempt ignored files
from changes. Clone-local `.git/info/exclude`, `core.excludesFile`, `core.ignoreCase` and untracked `.gitignore` files
cannot exempt changes. An untracked `.gitignore` in a non-ignored directory is itself a change, even when it ignores
itself. Names are matched case-insensitively; an untracked ignore file under any case is a change. Ignore files inside
ignored directories are not read. Apply these rules inside each initialized submodule too, using its own trusted reader and
filter blanks. Superproject status uses `--ignore-submodules=dirty`, so git never starts a child inside a submodule;
the core checks each indexed gitlink itself. A missing folder is a status change. An empty uninitialized folder passes;
a nonempty folder without `.git`, or a non-directory at a gitlink, refuses `uncommitted-changes` and names removal or
`git submodule update --init -- <path>`. Prefix nested paths with their submodule path. Nesting beyond eight levels
refuses `evidence` and names flattening the submodules.
**Proposed (#509).** A harness can write a self-ignoring ignore file before any run, for example OpenCode's
`.opencode/.gitignore`. So `start` saves a baseline in the run folder, as `ignore-baseline.json`. It holds each untracked
ignore file at the top level and each untracked file those files hide, with a hash of its kind, execute bit and bytes.
`start` accepts what it saves. A later check of the run's branch exempts a saved ignore file only while its hash is
unchanged. Each file it hides still counts when it is new or its hash changed. A new or changed untracked ignore file
counts as today. A file whose deciding rule is in a committed ignore file is not saved and does not count; git's last
matching rule decides, so a deeper untracked file can still claim it. More than 20,000 hidden files
refuse `uncommitted-changes` and name the ignore files. A path or ignore rule that cannot be represented as UTF-8
refuses instead of being checked under a different name. File hashes are streamed without loading whole files. A run
without the file, or with an unreadable one, exempts nothing. Submodules keep the strict rule. Known limit: any ignore
file that exists before `start` passes, including one an agent wrote before the run began.
Run state under `.git/adlc-next` does not count. Files under `.adlc/changes/<run>/` are not exempt.
The core tests exercise this working-tree rule; the statement vectors check the stored bytes without a repository.
Every clean-check read pins `core.checkStat=default`, `core.trustctime=true` and `core.ignoreStat=false`; Unix also
pins `core.fileMode=true` and `core.symlinks=true`. Read the person's `core.autocrlf` once per level and pin it on reads.
At top level, refuse `core.worktree` with an unset action, except for git directories under another git directory's `modules`
folder. In a recursive submodule check, its resolved top-level folder must still equal the submodule folder.
For skip-worktree or assume-unchanged paths present in the working tree, the core and signal diff share a comparison
of type, mode and raw bytes with the indexed blob, without clone conversion. Modes `100644` and `100755` require a
regular file and, on Unix, the matching owner execute bit. Mode `120000` requires a link whose text equals the blob;
on Windows a regular file with those bytes also matches. Mode `160000` requires a directory whose HEAD equals the
indexed commit, checked recursively. An uninitialized folder is checked as described above.
When the person's system or global `core.autocrlf` is true, LF-to-CRLF checkout bytes without NUL also match for regular
files. A mismatch refuses even when git status hides it. Matching flags alone do not prevent reading the diff.
Absent skip-worktree entries pass only with `core.sparseCheckout` enabled; other absent flagged paths refuse.
Absent sparse-checkout entries retain their indexed diff content. Index and gitlink paths keep their bytes on Unix;
Windows refuses non-UTF-8 paths and names renaming them to UTF-8 before retrying done.
Submodule changes count regardless of configured ignore settings. Before running a checked-step or minimal check,
the core requires a clean tree and records HEAD. After the check, it refuses a changed HEAD or dirty tree before
writing a statement, even when the check itself reports failure. Planning checks retain their exemptions.

An eval run's closing `certificate` or `minimal` statement carries one `eval-record` evidence entry.
Its scrubbed JSON has `schema: "adlc.eval-record/1"`, `digest` (the startup config's SHA-256),
`policies` (the policy-name map from `eval.json`) and `interventions` (counts at close).
It contains no brief, model reply or key path. Each new closing statement also carries one `usage` evidence entry.
Its scrubbed JSON has `schema: "adlc.usage/1"` and the run usage summary. If the summary cannot be built,
`usage` is `"unknown"` with a short `reason`. If even the fallback cannot be stored safely, or the blob cannot be stored,
close continues without the entry.
The gate does not check usage blobs for pass or fail. `verify --chain` checks each usage entry against the local evidence
ref when present; an absent local ref reports `not checked` only for well-formed digests (§7.3). A retried close reuses the certificate already written
for HEAD and stores no new usage blob.
A signing or statement-append failure after storing usage can leave an unreferenced usage blob.
The `statements.eval-record` and `statements.usage` [vectors](../conformance/vectors/evidence/statements.jsonl)
pin the references; the [lifecycle tests](../crates/adlc-core/tests/full_lifecycle.rs) check the stored records and their digests.

### 9.3 Signing

Eval mode never uses the person's key. `Signer::Eval` signs with the configured eval key, or leaves
the statement unsigned when none is configured. Its author and committer are
`adlc-next eval <eval@adlc-next.invalid>`, with `Adlc-Signer: eval` and `Adlc-Actor: eval`.
Every eval signature outcome and the chain summary are `eval`, never `certified`.
A real run accepts only a `person` plan approval, or an express approval where it is allowed (§6, **Proposed #465**), and a real chain. The
`signing.identity.eval-approval-never-certified` vector pins this identity rule.

- A statement is signed by the person who ran the step. It shows who ran it. It does not prove that the step ran
  correctly.
- **The gate decides by identity, not by a list of keys** (**decided**). A policy names who may certify, for
  example everyone whose committer email is in the organisation's email domain. We store no keys, in the repository or
  anywhere else.
- **How** (**decided**, spike 7): each statement commit is signed with the developer's normal git signing key (GPG or
  SSH), which the git host already holds. The commit's own signature is the statement's signature; there is no separate
  signature file. The gate asks the host's API whether the commit's signature is verified, and checks that the verified
  committer email is in the allowed domain. This works for commits that only a `refs/adlc/...` ref reaches, and needs
  only a read token in CI.
- The core stages a step's statements locally and publishes the run's differing refs together in one atomic push.
  Publication runs at `start`, during a person's approval, at most once per `done` when the step is checked, the refs
  changed, unpublished local refs remain or the run waits for the owner, and at close. Run state records the last
  successfully published ref tips; a failed publication leaves them unchanged, so unchecked retries still publish.
  A checked step's retry still attempts publication. Unchanged refs need no push. This lets
  the host see each statement commit and record its verification before certification.
- At close, the push also sets `refs/heads/<run branch>` to the certified commit, unless origin's default branch is the run's branch. Earlier publications never push the branch, except team review (§6, **Proposed #464**), which pushes it fast-forward only to the plan commit; run state's published tips cover only `refs/adlc/…`. The branch is never forced. When origin's branch exists and the certified commit does not contain it, publication pushes nothing and names the conflict. A rebase changes the certified change, so the owner either replaces origin's branch by hand or starts a new run on a new branch.
- Read the default branch from `refs/remotes/origin/HEAD` and from each push URL's HEAD with `ls-remote --symref`. Either one counts: if any names the run's branch, leave it out of every push. A failed query refuses publication before anything is pushed.
- The first supported host is GitHub. Another host needs its own verification adapter.
- Publication's remote queries, config preflight, `ls-remote` and push use trusted git with its filtered PATH, not git
  from the clone. Keep the person's environment and system/global config. Pin `GIT_ALLOW_PROTOCOL=file:git:http:https:ssh`,
  `protocol.ext.allow=never`, `protocol.fd.allow=never`, `core.hooksPath` to the null device and `push.gpgSign=false`.
  Push uses `--no-recurse-submodules`, `--no-verify` and the existing atomic ref list. Keep `GIT_TERMINAL_PROMPT=0`
  and `GCM_INTERACTIVE=never`.
  Publication also disables config-defined hooks (`hook.<name>`) from every config scope.
- Local push and ref-query destinations use the trusted git's `receive-pack` and `upload-pack`, with hooks disabled,
  `core.alternateRefsCommand` empty, `receive.denyCurrentBranch=refuse` and `receive.autogc=false`. Resolve all push
  URLs first; a remote mixing local and network URLs refuses and names using one kind of push URL before retrying.
  Local destinations also disable their config-defined hooks (`hook.<name>`).
- Before publication, refuse clone-local or worktree program keys, including included config files:
  `credential.helper`, `credential.<url>.helper`, `core.sshCommand`, `core.gitProxy`, `core.askPass`,
  `remote.<name>.uploadpack`, `remote.<name>.receivepack` and `remote.<name>.vcs`. Compare section and key without case,
  but keep the subsection as written. The error names the key and moving it to global config, optionally under
  `[includeIf "gitdir:<clone>/"]`, or removing it with `git config --local --unset-all <key>`.
  These keys remain usable from global/system config. `GIT_SSH_COMMAND` and `GIT_SSH` are the person's settings.
  A build runs project code that can write `.git/config`, so clone-local config counts as the change's.
  `url.*.insteadOf` and `pushInsteadOf` count like `remote.origin.url` and remain allowed; the protocol allow-list
  stops program transports reached through them.
- Also refuse clone-local/worktree `http.sslVerify`, `http.sslCAInfo`, `http.sslCAPath`, `http.proxy`,
  `http.curloptResolve`, their `http.<url>.<key>` forms and `remote.<name>.proxy`, including through includes.
  These change TLS or proxy handling for credentials; use the same move-to-global or removal action.
  `http.<url>.extraHeader` remains allowed for CI checkouts.
- On the developer's machine, git-mode approval checks only signature shape, not the signature: exactly one `gpgsig`
  header (`gpgsig-sha256` in a SHA-256 repository), in the commit's header block, starting with a PGP or SSH signature
  armor line. It does not run a local signature verifier or load keys. Only the host check counts for certification.
- Leavers: the gate checks the email domain only, with no membership check (**decided**). A person who leaves can certify
  until their address is removed from their host account; removing it is part of offboarding.
- Rejected: Sigstore keyless signing, because its public logs record the signer's email for every statement. The shared
  organisation key is no longer needed as a fallback.
- A statement from someone the policy does not allow, such as an outside contributor, is evidence only. The change is
  not certified until a maintainer runs the review and signs (**decided**).
- Outcomes are `certified`, `evidence-only`, `unsigned`, and `eval` (§7.5). Unsigned mode is available and always reported. An unsigned
  chain needs no host token. A mixed chain is evidence only; every statement must be certified to certify a chain.
- An allowed email has exactly one `@`, a non-empty local part, and an exact, case-insensitive domain match. Subdomains,
  look-alikes, and trailing dots do not match. Policy domains are lowercase ASCII; `github.com` and its subdomains
  cannot be allowed. `verified: true` alone is never enough: a host-signed commit with a noreply email is evidence only.
- Each statement commit carries `Adlc-Actor: run`, or `Adlc-Actor: person` when written by a person's approval. A
  person approval also carries `Adlc-Approval-Source: terminal` or `chat` (**proposed**, #276), before
  `Adlc-Signer`. **Proposed (#465).** An express approval (§6) carries `Adlc-Actor: express` and no approval source,
  and is signed by the run's signer. It is evidence only (`approval-by-express`) unless the verifier allows express
  approvals; then it is judged like a person's approval. The gate allows them only with `gate.allowExpress` (§10);
  `verify --chain` and the core's own summary read that key from the config at the run's base commit, never the
  working tree. A person approval without the trailer is from the terminal. The source is a record; the gate accepts
  both. When the same person already approved the same plan, the existing statement and its first source stay. The run
  log also gets a `plan-approved` event with `source`, `commit` and `digest`. A
  `plan-approval` without exactly one `person` actor is evidence only (`approval-by-run`). Approval binds the ticket,
  the preceding statement, and `{name: "approved-plan", digest: Covered::hash()}`. Changed covered text voids it.
- GitHub verification uses the commits API with only `contents: read`. Unexpected status, payload, or commit SHA fails
  closed. A read token is never stored in statements or logs.
- **Proposed (#324).** An existing-work owner record is a snapshot recorded by the run, not host verification of
  approvers. It claims a GitHub read of approving reviews of `H` at `readAt`, not authorship, code reading or current
  approval. A forged environment or local state can lie. Signatures attest to the record's signer, not its truth.
  Owner kind never relaxes a check; a person's approval of the as-built plan is always required.

### 9.4 Raw evidence

- Content-addressed files in the evidence ref: review packets, reviewer answers, transcripts, screenshots, test output
  summaries, lesson records.
- **Never stored:** a copy of a diff. A statement names the commits; the reviewed commit is pinned by its ref (**decided**).
- Before writing text evidence, the core replaces known secret values from `AI_GATEWAY_API_KEY`, `ADLC_JUDGE_API_KEY`,
  `GITHUB_TOKEN` and `GH_TOKEN` with `[redacted]` before matching secret patterns, so a pattern cannot leave a fragment
  of a known value.
  It also redacts PEM private-key and PGP private-key blocks (including an unterminated block),
  `Authorization:` header values, `Bearer` values, GitHub token prefixes (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`,
  `github_pat_`) with a value, `AKIA` followed by at least 16 alphanumeric characters, and Slack tokens beginning
  `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-` or `xoxs-` with a value. It redacts quoted or unquoted values after `token`,
  `secret`, `password`, `api_key` or `apikey` in `key=value` or `key: value` forms. An underscore before a key name
  also starts a match, so names such as `OPENAI_API_KEY`, `client_secret`, `GITHUB_TOKEN` and `DB_PASSWORD` count.
  `=>`, `:=`, `?=` and `+=` also separate a key and value. `==` and `===` count as comparisons only when whitespace follows them;
  unspaced values redact under the usual value rules. `::` and type annotations without assignment do not match.
  Typed assignments (`key: Type = value`) match a type run without whitespace, quotes, `=`, `,`, `;`, `)`, `{` or `}`,
  with balanced angle brackets, followed by a single `=` with whitespace before and whitespace or a quote after it,
  or a quote directly after `=`. If the typed value does not match, apply the ordinary field rule. An unquoted key or
  `Bearer` value must have at least six characters, a digit, or one of `-_./+=~`; quoted values always count.
  Unquoted values end at whitespace, a comma, semicolon, `}`, `]`, `)`, or either quote; the terminator stays.
  URL credentials in `scheme://[user]:value@host`, where the user may be empty, replace `value` with `[redacted]`.
  In `scheme://user@host`, redact the entire user only when it has at least 16 characters; shorter service users stay.
  Prefixed tokens still redact under their own rules.
  JWTs (three non-empty base64url segments, with the header starting `eyJ`) are redacted too.
  Header names, `Bearer` and these key names are case-insensitive. Bare token prefixes and longer, unrelated key
  names without a matching underscore-separated suffix are not secrets.
- Text evidence must be UTF-8. Screenshots keep their bytes, but a screenshot containing a known secret value is
  refused before storage. This does not detect text rendered in image pixels.
- Scrubbing happens before the diff-copy check and before hashing. The content address names the scrubbed bytes,
  never the original text. Existing `[redacted]` markers stay unchanged.
- Repeatable means that the same text and known values produce the same scrubbed bytes, and scrubbing those bytes
  again with the same known values leaves them unchanged (**decided**).

Limits of clean readers, publication and scrub (issue #126):

- Global/system config and the environment are the person's. This is not a sandbox.
- Clone-local program keys refuse even when the person set them; git keeps no record of who set a key.
- Remote helpers outside `file:git:http:https:ssh` refuse.
- A flagged filtered path, including Git LFS, refuses. Stale stat information can report a filtered file as changed
  until the person's git refreshes the index.
- The person's `autocrlf` permits LF-to-CRLF-only flagged differences even under `-text`; readers do not load clone
  attributes for this comparison.
- Unix filesystems without an execute bit make a flagged `100644` path refuse.
- Config changed between the scan and command is not caught.
- Submodules deeper than eight levels refuse.
- Review snapshots (`adlc-review`) and change packs (`adlc-packs`) still use PATH git and clone config. Discovery in
  `adlc-core/src/git.rs` follows `core.worktree` with PATH git. The clean check refuses redirects itself, but a run
  started at the top of a submodule checkout trusts that submodule's `core.worktree`. Follow-up #137 covers both.
- Windows git has no stat-cache change time. An edit keeping size and restoring mtime is not seen. There is no
  execute bit or link type to check, so `core.fileMode` and `core.symlinks` stay as the clone sets them.
- Some Unix git builds compare change time only to whole seconds. A same-size edit with restored mtime within
  that second can also escape the stat cache.
- Absent skip-worktree entries pass when the clone enables `core.sparseCheckout`, which the clone controls; the
  committed tree still holds the file.
- Publication PATH keeps only trusted-permission folders. Bare-name credential helpers in group-writable folders
  (for example a group-writable `/usr/local/bin`) are not found; configure them by absolute path.
- Scrub does not recognise call-wrapped values such as `Some("…")` or types containing quotes.
- Scrub misses unspaced typed assignments such as `password:string=value`; telling a type from a padded value
  needs language knowledge.
- Local evidence writes in `git.rs` and `sign.rs` (`update-ref`, `mktree`, `hash-object -w`, commit) still use git from
  PATH with clone hooks. Follow-up #134 covers those writes without changing the person's signing setup.

### 9.5 Protection

A signature shows that a statement was not altered. It cannot show that one is missing. So the gate copies every
statement it has verified to a place only CI can write, and fails when a statement it saw before is gone (**decided** as
a design; **to verify**: spike 3 could not test it on a private repository of a personal account).

## 10. The pull request gate

Both `verify --chain` and the pull request gate refuse an eval chain in `warn` and `enforce` modes,
exiting 1 and naming `--allow-eval` as a harness-only action. Full-gate `off` performs no check;
`verify --chain --mode off` is a usage error (exit 2).
`--allow-eval` is a valueless CLI flag. Full-gate use also requires `gate.allowEval: true` in
the trusted base config or its trusted-base policy. Its default is false. A pull request's config
cannot enable it. Do not set it in a production repository's gate policy.
Successful eval checking has the distinct verdict `Eval` (exit 0), never `Pass` or `certified`;
the gate posts no status comment for eval evidence. Each statement and the signature summary say `eval`.
Structural links, required steps and approved-plan coverage still have to hold.
`verify --chain --allow-eval` requires `ADLC_NEXT_EVAL` to name the original config and always
requires a covered eval plan approval, even for a minimal chain. Its configured key is verified (§7.5).
The engine refuses to start a minimal eval run (§7.5). If the approval check fails, `verify --chain` says whether
the chain has no plan approval, the approval covers other text, or the eval policy is not `approve`.
The flag changes nothing for real `--chain` checks. See the
[verify tests](../crates/adlc-core/tests/verify.rs) and
[gate tests](../crates/adlc-gate/tests/gate.rs).

**Proposed (#465).** `gate.allowExpress` is a boolean, false by default, read like `gate.allowEval` from the trusted
base config or its trusted-base policy; a pull request's config cannot enable it. Without it, an express plan
approval is the finding `Plan approval by the express lane is not accepted here (gate.allowExpress); a person must
approve the plan in a new run.` and the chain is not certified. With it, the approval counts as a person's approval,
and the status comment says `Plan approved by the express lane; no person approved the plan.` A chain with a person
approval reads exactly as before.

**Proposed (#15).** The gate requires no `pull-request` statement. The ticket's planned steps omit this personal
workflow tail; the certificate remains the last statement.

`adlc-next verify` runs in CI from the trusted base branch. It never runs code from the pull request (**decided**).

1. Computes the signals from the diff.
2. Finds the ticket in the pull request's files, or finds none.
3. Fetches the certificate ref and verifies every signature against the allowed signers.
4. Checks that the chain has a passing statement for every step the signals require, that its subject matches the pull
   request's change, that frozen tests were not edited after `test-first` or `base-proof` (**Proposed #324**), and that
   no statement seen before is missing.
5. Reports.

| Repository mode | A required step is missing |
|---|---|
| `off` | Nothing |
| `warn` (default) | One comment |
| `enforce` | The check fails |

Output (**decided**): one status comment that is edited in place; an inline thread for each rule finding still present
on a line the pull request adds, resolved when the finding is gone; inline comments where a person must decide. A
pull request written outside the tool starts a run for existing work with `/adlc-next` on its branch (**Proposed #324**).
It gets a plan, person approval, base proof and the normal checks its signals require, not only the steps missing
from an earlier process.

**Proposed (#324).** The gate re-derives the merge-base, diff, signals and patch id from its trusted view. A ticket
`existingWork` object, or `existing-work` in the ticket or any statement, requires `base-proof`, person plan approval
and `review` with `spec-diff`. Any `test-first` statement in that chain is a finding. The gate trusts the signed
proof result; it does not execute the tests. It checks the recorded base and head against history and patch id,
the approval digest and the frozen tests, config and ticket. A clean rebase can match by patch id; when original
objects remain, the whitespace-exact diff must match too. The rebased proof boundary must hold the sealed ticket,
not just an earlier code commit with the same patch id. With pruned original objects, the approved patch id and
current ticket supply that binding.
At plan-approval verification, a `Known gaps` section without `existing-work` is a finding. A ticket with
`existingWork.intent.source: "request"` requires a nonblank section; `None.` is valid. Other existing-work chains
may omit it for compatibility with older runs. Planning requires it for every new existing-work run (§4).

Only a successful check includes the existing-work summary, both in text and JSON `existingWork`. The gate derives
the commit list and count from history, not the ticket's display list. It shows up to 20 commits, then `+N more`.
Subjects and logins are scrubbed and escaped. The status comment includes:

```text
Existing work: <N> commits on base <12-character base>, up to <12-character head>.
- <7-character sha> `<subject>`
Owner: approved on GitHub by `<login>` at <recorded head>, pull request #<N> (recorded by the run, not checked).
Intent: from the pull request description.
Tests were not written first. The core proved them against the base (base-proof).
```

For `runner`, the owner line is `Owner: the person who ran it (<reason>).` Intent can instead name the commit
messages or the owner's answer. With source `request`, the line is `Intent: from the request.` The tests line is
fixed even for a `no-tests-required` proof; that evidence makes
no test claim. [Gate scenarios](../crates/adlc-gate/tests/existing_work.rs) pin the derived report and rebase checks.

The gate accepts statements written by any tool version that the release channel has published.

## 11. Packs

### 11.1 Language pack

A folder (**decided**; the rule format comes from spike 2):

- `pack.json`: the manifest below.
- One or more `*.wasm` files: the tree-sitter grammars, named in the manifest.
- `rules.json`: the mutation rules.
- `lint.json`: lint rules, when a static check names them.
- `LICENSE`: the grammars' licences.
- `test-repo/`: the test repository that the pack must pass.

The manifest:

```json
{
  "schema": "adlc.pack/1",
  "id": "typescript",
  "files": ["**/*.ts", "**/*.tsx"],
  "testFiles": ["**/*.test.ts", "**/*.spec.ts", "**/*.test.js", "**/*.spec.js", "**/*.test.mjs", "**/*.spec.mjs", "**/*.test.cjs", "**/*.spec.cjs", "**/__tests__/**"],
  "testFocusSkipMarkers": [".only", ".skip", ".fixme", ".skipIf", ".runIf", "xit", "fit", "xtest", "xdescribe", "fdescribe"],
  "test": { "command": null, "results": "junit" },
  "staticChecks": [
    { "id": "typecheck", "command": "node node_modules/typescript/bin/tsc --noEmit", "scripts": ["typecheck:affected"] },
    { "id": "security-lint", "lint": "lint.json", "testFirst": {} }
  ],
  "syntaxCheck": "…",
  "grammars": [
    { "files": ["**/*.tsx"], "wasm": "tsx.wasm" },
    { "files": ["**/*.ts"], "wasm": "typescript.wasm" }
  ],
  "rules": "rules.json"
}
```

- `test.command` is `null` in the shipped pack; the repository sets it. Results are read as JUnit XML or TAP.
- `testFiles` also names JavaScript tests, so they count for `test-first`. The pack's `files` stay TypeScript,
  so a JavaScript-only project runs no TypeScript checks at `static-checks`.
- `testFocusSkipMarkers` is an optional list of nonempty literal strings, empty by default. The core checks appended
  text for these markers in existing test files. A marker edge that is a letter, number, `_` or `$` cannot touch another
  such character, so `.skip` does not match `.skipped` and `xit` does not match `exit`. The match is textual: other spellings, such as
  `#[cfg_attr(test, ignore)]` or `it['only']`, are not caught.
- **Proposed (#202).** Repository `test.scopes` lists `{paths, command}` entries beside `test.command`. Each step
  selects from its checked tree using the packs' changed-file reader, including deleted and renamed-away paths.
  Drop run data exempted by §5. If exactly one entry's relative path globs cover every remaining file, run its command.
  With no remaining files, no covering entry or several covering entries, run `test.command`. A changed
  `.adlc/config.json` always runs `test.command`, even if a scope covers it. Do not save the choice
  in run state. Mutation selects from the same snapshot its cache key hashes; the selected command is in that key.
  The whole config still freezes at test-first, or base-proof (**Proposed #324**). Done-when checks, budgets and limits do not change. Commands run
  without a shell. They split their words as checks do (§4).
  See [the decision and limits](decisions/0202-scoped-test-commands.md).
- **Proposed (#480).** Before re-review, test the fix's diff, including changed tests and deleted paths but not run
  data under `.adlc/changes/` (§5): run each covering command once in config order, or run `test.command` once if any
  path is uncovered or `.adlc/config.json` changed. A changed frozen config still refuses the check. A fix that
  reaches the rounds limit skips the quick rerun; if review later passes, the final full build covers it.
  These quick checks are not statement evidence.
- A static check names exactly one of `command` and `lint`. A command check may set `"kind": "format"`; a lint check cannot.
  A `lint` check runs inside the core with the pack's embedded rule data and grammars. It can be replaced like any check;
  its command label is `adlc-lint <file>`.
- **Proposed (#460).** A command check may set `scripts`, a list of root `package.json` script names in preference
  order. Names use ASCII letters, digits, `.`, `_`, `:` or `-` and cannot start with `-`. First use a
  `.adlc/config.json` `staticChecks` override if set. Otherwise, use the first named script whose text is identical
  at the run's base and in the working tree, with unchanged package manager settings. Run it as
  `<manager> run <name>` from the root. The first root lockfile **at the run's base** in this order picks the manager:
  `pnpm-lock.yaml` (pnpm), `yarn.lock` (yarn), `bun.lock` or `bun.lockb` (bun); otherwise use npm.
  The root `.npmrc`, `.yarnrc`, `.yarnrc.yml`, `.pnpmfile.cjs`, `pnpm-workspace.yaml`, `bunfig.toml` and the
  selected manager's root lockfiles must be regular files with identical bytes, or absent on both sides.
  For npm, this includes `npm-shrinkwrap.json` and `package-lock.json`; for Bun, it includes both lockfile names.
  The root `package.json` `packageManager` field must also match, including whether it is present.
  With no eligible script, use the shipped command. On `test-first`, `build` and `static-checks`, append one
  sentence to the packet's `instruction` naming any selected script, config override, or script fallback and
  its reason. Include only checks from built-in packs that own a changed file that still exists. Leave the
  instruction unchanged if every applicable check uses its default without a script fallback.
  Only the TypeScript pack's typecheck has a script preference; security lint stays in process unless explicitly
  overridden. A script is only as safe as the files it reads, including nested package scripts, other tool configs
  and lifecycle hooks. Reviewers can inspect tracked changes to those files in the diff.
- **Proposed (#404).** A pack may supply `setup: {tools, missing, fix}`. `tools` lists repository-relative tool file
  paths, `missing` lists literal error strings, and `fix` tells the reader how to install the tools. At `static-checks`
  and during mutation `syntaxCheck`, a missing tool used as a word of a shipped command refuses as `setup` before
  it runs. Repository overrides and package scripts are not preflighted. The output scan covers the `test-first`
  test command in the working checkout, `build` test and Appendix commands, `static-checks` commands, and the
  `mutation` baseline test and `syntaxCheck`. It does not scan `test-first` static checks, exported base trees,
  or individual mutants. It uses every built-in pack's `setup` data, even in repositories that do not use that
  pack. A failing command matches if one output line contains both
  a `missing` string and a `tools` path from the same pack, with either slash, and the reported path is missing.
  Use the quoted path after the `missing` string, resolving relative paths from the repository root. Without a
  quoted path, check the `tools` path under the root. A program that cannot start or is not found refuses as `setup`
  for test commands, `syntaxCheck` and static checks in the working checkout, except that missing static check
  programs still pass through at `test-first`. A missing Appendix program counts as a failed try. When an ordinary
  check failure and a setup failure occur together, report both and count the try.
- `"testFirst": {}` opts a static check into `test-first`. Command checks may set `testFirst.allow` to a list of
  nonempty literal prefixes matched at the start of a diagnostic header for grouped output, or after the file and
  location for line-based output. `testFirst.refuse` lists nonempty literal substrings that override `allow` when
  found anywhere in the diagnostic. Lint checks cannot set either list. Unknown keys are refused. Format checks
  cannot set `testFirst`; they already run before opted-in checks.
- Static commands run without a shell. They split their words as checks do (§4). An unquoted standalone `{files}`
  argument expands to that pack's changed files that still exist, one argument per path. Without it, the command runs
  once for the project. Repository `.adlc/config.json`
  `staticChecks` maps `pack/check-id` to replacement commands; unknown keys are refused. This config freezes after `test-first` or `base-proof` (**Proposed #324**).
  Each check that runs with an override or script is named in the `static-checks` statement (§9.2), even if the command
  equals the shipped command. Choices for packs with no changed files are not recorded. Static checks delete the
  old `static-checks.json` diagnostic record in the run folder before checking, and write a new list of `{check, command}`
  entries only after all checks and frozen-file and snapshot checks pass. No replacements produces an empty list.
  Statements rebuild the list from the verified frozen config, run base and working tree, not this diagnostic file;
  planting or overwriting it cannot hide a replacement.
  The tool records replacements but does not judge them: a no-op command can still pass. This rule does not cover
  replacements for `test.command` or mutation commands.
- Changed-file and changed-line reads never run configured filter programs. Paths filtered now or at the run's base
  compare raw working-tree bytes with the base blob, so even a smudge-only difference counts as changed. For other
  paths, changed-line reads normalize CRLF when `core.autocrlf`, `text` or `eol` calls for it; `-text` keeps raw bytes.
  They do not apply `ident` or `working-tree-encoding`. See [the decision and limits](decisions/0077-filtered-pack-changes.md).
- For a pack with generated mutants, the unmutated baseline must pass `syntaxCheck` before mutation starts. After a
  mutant's test command fails without a reported test failure (§6), its owning pack's `syntaxCheck` classifies it as
  `killed` or `unviable`. A reported test failure skips this extra check. These
  commands also run without a shell; `{files}` expands to the pack's mutation-target files for the baseline, and the
  one mutant file for classification. A missing check or tool, a spawn error or a classification check killed by a
  signal refuses the result with a next action. A classification timeout uses the remainder of the mutant's limit;
  it is never treated as a compile failure. Pack authors must choose a check that covers their language's viability.
- Index flags do not hide changed files. An assume-unchanged or skip-worktree file whose bytes differ from the index
  refuses with the `git update-index` repair. A flagged file matching the index still counts against the run base;
  an absent entry in a sparse checkout is allowed. See [the scenarios and limits](decisions/0059-forged-run-state.md).
- Each grammar is a WebAssembly file, sandboxed and the same on every platform (**decided**, spike 2).
- `grammars` maps file patterns to grammars, because one language can need more than one, such as TypeScript and
  TSX (**decided**). A file uses the first entry whose pattern matches it. A file that matches `files` but no grammar
  entry is not mutated, and the mutation statement names it. A pack with one grammar has one entry.
- Every rule applies to every grammar of the pack. A rule may list `grammars` (the file names) to limit it. A rule whose
  query does not compile on a grammar it applies to is a pack error, found when the pack is loaded.
- A mutation **rule** is data: a name, a tree-sitter query that captures `@target`, and either `replacement` (fixed text)
  or `substitute` (`pattern`, `replacement`, `all`), where the replacement may add or subtract a fixed number from a
  captured number. A rule cannot run code.
- Every pack ships a **test repository** with a failing test, a passing test, a hollow test that must be caught and a
  strong test that must pass. A pack is supported only when it passes.
- Three tiers: built in, add-on, and local to a repository (**decided**).

### 11.2 Rule pack

**Proposed (#23).** The built-in accessibility pack is prose only. Append it only to accessibility system instructions.
It covers names, keyboard and focus, alt text, semantics before ARIA, contrast and non-color signals, form errors,
live regions, heading order, reduced motion and target size, with WCAG 2.2 AA as its reference.

A named set of checks and prose that a directory can turn on, such as accessibility. Same tiers. Team prose stays in
`REVIEW.md` and goes to the planner, the builder and the reviewers for the directories a change touches (**decided**).

### 11.3 Lint rules

The always-on common rule `run-data-reference` refuses changed text lines outside `.adlc/` that name `.adlc/changes`, including paths split at path separators on one line. It excludes the secret rules' lockfile, binary and generated types, plus `.json`. It allows the usual reasoned ignore and has the limits in §9.2.

The `adlc.lint/1` format is data, never executable code. The
[schema](../crates/adlc-lint/schema/adlc.lint-1.schema.json) defines rule ids, severities, messages, fixes, file globs,
test-file selection and matchers. A rule chooses exactly one of a tree-sitter query, a text pattern, a nesting limit
or a file-name match. The loader refuses unknown fields, invalid globs, unsupported predicates and queries that do
not compile on every selected grammar. Queries capture `@finding`; relation queries capture `@context`.

`requires` and `unless` express four relations: `in-file` finds context anywhere in the file; `inside` puts the finding
inside context; `contains` puts context inside the finding; `before` puts context earlier in the same nearest `scope`.
Optional `same` pairs compare captured text. Queries allow only the ten text predicates: `eq?`, `not-eq?`, `any-eq?`,
`any-not-eq?`, `match?`, `not-match?`, `any-match?`, `any-not-match?`, `any-of?` and `not-any-of?`. They cannot set
properties, test properties or call a general predicate. These are syntactic checks, not cross-file data flow.

An ignore names specific rules and a reason:

```text
// adlc-lint-ignore rule-id,other-rule -- This fixture exercises trusted generated expressions
# adlc-lint-ignore-file rule-id -- This generated fixture tests the documented fallback
```

A trailing comment targets its own line. A standalone comment targets the next nonblank line that is not another
standalone ignore. `-file` covers the file. There is no wildcard. Comment marks, block closers and JSX placement
follow the [lint guide](../crates/adlc-lint/README.md#ignores). A reason needs at least four meaningful words and
twenty characters; stock phrases, even padded with filler, fail. Unknown rule ids and attempts to suppress
`ignore-needs-reason` or `lint-incomplete` produce an unsuppressible `ignore-needs-reason` error. Invalid ignores
never suppress a finding. An unused ignore produces advice. Usage is computed before changed-line filtering.

Checks inspect the whole file but count findings only on the run's trusted changed lines. A query or nesting
finding counts if any line of its node changed; a text or file-name finding counts only on its own line. New files
count every line. A renamed file counts as a new file, as for every changed-line read, except for the text-size finding below.
Ignore problems count only on changed comment lines. Ignores, valid or not, are listed when their comment
or target changed, or when a file ignore covers a changed file. Errors refuse static checks; advice never fails them.
Symbolic links are not linted.

A pack that owns changed files runs its lint data unless that check has a repository replacement. Replacements run
as commands and are recorded under §9.2. Common rules run on every changed file that still exists, including files
no pack owns and run documents. They cannot be replaced. Known ids include every built-in pack, even when replaced,
and the engine ids. Other tools' disable comments never suppress adlc-lint. Blanket disable comments are refused
by `lint-off-blanket`; rule-specific disables are advice. Both are listed for review. Generated-file and Markdown
exceptions are documented in the lint guide and pinned by rule vectors. Disable-comment and URL-password rules
also exclude the token-format rule's lockfile, binary and generated names. They still select other JSON files.

The [report schema](../crates/adlc-lint/schema/adlc.lint-report-1.schema.json), `adlc.lint-report/1`, holds sorted
`findings`, `ignores`, `listed` and `skipped` lists. Static checks remove `<run dir>/lint.json` before checking and
write the report afterwards, on pass or failure. It is a diagnostic only: nothing reads it back as evidence or to
skip checks. One `adlc-lint` failure entry lists up to fifty errors with path, line, column, rule, message and fix,
then counts the rest. Parse and query limits produce `lint-incomplete` errors. A changed file above the text-size
limit produces one `lint-incomplete` error if any error-severity text rule selects it. If only advice text rules
select it, it produces advice instead. No selected text rule means no size finding. Split the file and retry.
The common rules do not select lockfile, binary or generated types for text-size findings. For a pure rename,
each text rule selecting the new path must also select the source path to skip its size finding. This includes
the document's file globs and the rule's file globs, excludes and source test-file flag, across every document.
Any uncovered error rule produces an error; only uncovered advice rules produce advice. Its mode and content
must match its source on the base, after the same line-ending normalization as changed-line reads. Neither path
may have a clean filter. The skipped-text entry stays even when every selecting rule covered the source.
Rename status alone is not enough. An edit, a mode change or a copy does not qualify. Other rules still run.
A file at exactly the limit is scanned.

The review packet's optional `lint` field is recomputed from the reviewed tree and the packet's changed lines, never
from the run folder. It uses every owning pack's built-in lint data, even when the repository replaced that check.
`ignores` holds own ignores (`kind: "adlc-lint"`, rules, reason, line, target and scope) and
listed disable findings (`kind: "other-tool"`, rule and line), each with its path. Rule names and reasons use the existing secret
scrub. `advice` holds rule, path, line and message. Every listed ignore naming `run-data-reference` comes first,
with its reason; the two-hundred-entry cap never cuts these ignores. They raise no signal on their own.
Other ignores fill any room left under that cap. Advice keeps at most two hundred entries.
`ignoresMore` counts only omitted other ignores; `adviceMore` counts omitted advice. Counts appear when nonzero.
No entries means no `lint` key, preserving packet bytes and hash.
Security and correctness reviewers audit every ignore for a false reason or a hidden defect.

## 12. Settings and policy

Eval mode is not a setting. An `eval` key in personal settings or repository config does not enable it.
`settings set eval …` is unknown. Only the process-start switch in §7.5 enables it.

**Dashboard repository list (#332).** `$XDG_STATE_HOME/adlc/repos.json`, or `~/.local/state/adlc/repos.json` when
`XDG_STATE_HOME` is absent or empty, stores `{"repos":["<canonical git common dir>"]}`. On Windows the path is
`%LOCALAPPDATA%\adlc\repos.json`. `ADLC_NEXT_REPOS` overrides it; an empty override disables the list. Relative
paths resolve against the current directory when the environment is read, before constructing the engine.
After persisting a successful `start`, the core adds its canonical shared git folder. It locks `<path>.lock`
(append `.lock` to the full configured list path, without replacing an extension), reads,
adds only a new entry, sorts and deduplicates, writes a same-folder temporary file, syncs and renames it. A registration
failure never fails `start`. Lock acquisition uses at most ten nonblocking attempts, with nine 50 ms waits between
attempts (450 ms of scheduled delay, no wait after the last attempt);
after that it skips registration, so a busy list cannot indefinitely block `start` or `serve`.
Dashboard collection reads the index only: it adds the current repository in memory, deduplicates linked
worktrees, keeps missing entries with `found:false` and skips their runs. Repo names come from the main worktree's
folder name. An unreadable list produces a `repos-unreadable` warning (§7.1), not a refusal; current-repository runs
still appear. Under the writer lock, `add_at` moves an unparsable list to `<path>.bad-<unix-ms>-<n>` and writes a fresh
list. It reserves a unique name without replacing older backups, including legacy `.bad` files. Other read errors
skip registration without changing the list; their warning names the file and the I/O problem to fix rather than
suggesting JSON recovery. Stored paths must round-trip exactly, so `add_at` skips non-Unicode shared git folders
without creating or modifying the index. Lossy path conversion is for dashboard display JSON only.

**Proposed (#235).** `init` owns only top-level `test`, `signing` and `models`. A present key is kept and never changed.
It never writes gate, policy, static checks, review or signals. It edits the root `.gitignore` only for §7.1's
run-document lines. It appends missing sections as text, preserving existing
members' bytes, order, indentation and line endings; a second run with nothing to add performs no write. It validates
the kept and merged owned settings before writing and refuses invalid JSON, a non-object or symlinked/wrong-type
config paths without changing them. It never stages or commits. The person reviews and commits `.adlc/config.json`
before a run. Root Cargo and package test commands are suggestions; when both exist, `init` names both and writes
neither. Git signing uses the lowercased domain of `user.email` only when the domain policy accepts it; otherwise it
skips signing settings with a fix. Default models are pinned and checked against this repository's configuration.

**Proposed (#202).** Repository `test` accepts only `command` and `scopes`. Each scope accepts exactly `paths`, a
nonempty list of repository-relative globs, and `command`, a nonempty string. Patterns follow the other path settings:
no empty, dot or parent components, leading slash, backslashes, colons or NUL. `scopes` requires a nonempty
`test.command`. Test-first, including a skipped test-first, validates before freezing. Invalid settings refuse with
`.adlc/config.json`, the key and the action to fix it.

**Proposed (#23).** `review.reviewers` accepts `contract.paths` and `accessibility.paths` arrays of repository-relative
glob strings, and `spec-diff.files` and `spec-diff.modules` integers from 1 to 10000. Unknown keys refuse with the key
and its next action. Patterns must be nonempty relative paths with no empty, dot or parent components or backslashes.
Union built-in, base and working paths. Take the lower base and working limits; omitted limits use the built-in
20 files and 3 modules. Settings only add coverage. An absent base config uses defaults; unreadable or invalid base
config refuses rather than falling back. `review.rounds` keeps its existing meaning.

**Proposed (#461).** `.adlc/config.json` may hold `{"pullRequest":{"skipTokens":["<token>",…]}}`: at most 20
distinct tokens, each 3 to 64 characters after trimming spaces, on one line without control characters. They only add to the built-in
markers (§6); the core uses both the run base's config and the working tree's. Other keys under `pullRequest`
refuse `config` with the key and its fix.

**Proposed (#5).** `.adlc/config.json` may hold `"signals": {"sensitive-code": {"paths": []},
"trust-root-change": {"paths": []}}`. Patterns use the path globs. Listed paths only add; built-in
trust roots cannot be removed. The core uses both the config at the run's base and the working tree.
**Proposed (#588).** `signals` may also hold `"wide-change": {"lines": 500, "files": 20, "modules": 3}`, each
an integer from 1 to 100000 and each optional. The lowest of the base, working and built-in values applies.

The run base must be a commit. Another object type, which only a changed saved base can produce, refuses
`signals-diff` and names starting a new run.
When the base commit or its config objects cannot be read, `start` and `done` refuse `base-config-unreadable`, name a fetch
(`git fetch --refetch --no-filter origin`) and never fall back to default rules. Read failures include the git command
and its first non-empty stderr line, without control characters, trimmed and limited to 300 characters.
Missing config uses defaults only after a successful
tree read confirms its absence. Lookup failures while reading the run base or its config refuse `trusted-git` with
the lookup's recovery action. Lookup failures inside the diff reader refuse `signals-diff`.

Three levels (**decided**). A lower level cannot change what a higher level locks.

| Level | File | Examples |
|---|---|---|
| Organisation | A policy file, named by `policy` in the repository's `.adlc/config.json` (**decided**) | Release channel, models per role, allowed models, consent guard, spend limit, locked signals, gate mode |
| Repository | `.adlc/config.json` | Language packs and test commands, signals added or relaxed per directory, review rounds, rule packs, gate mode, `signing: { mode: "git" \| "unsigned", emailDomain }` |
| Personal | `~/.config/adlc/settings.json` (`USERPROFILE` replaces `~` off Unix); `ADLC_NEXT_SETTINGS` overrides the path, with an empty value selecting personal defaults for reads and refusing writes | `pullRequest.hold` (boolean, default false) finishes after certification without a pull request; `worktree.mode` (`reuse` by default, `new`, `ask` or `off`) is read but its behaviour belongs to #325; `owner.away` (`off` by default, `5m`, `10m`, `30m` or `1h`) takes due planning recommendations; **Proposed (#464, #465):** `planReview.team` (boolean, default false) opens the plan for team review before approval; `approval.express` (boolean, default false) lets the core approve a plan without risk (§6); **Proposed (#468, #469):** `pullRequest.draft`, `pullRequest.titleRule`, `branch.nameRule`, `session.titleRule`, `questions.level` and `notify.waiting`, below |

A missing personal settings file uses defaults. The settings JSON lists these three keys, with title, meaning,
labelled and described options, default, current, source and `lockedBy`. Sources are `default`, `repository`, `personal`
and `organisation`, in increasing precedence. The working tree's `.adlc/config.json` may set `{"worktree":{"mode":"new"}}`.
Its `policy` names a repository-relative JSON object; `{"lock":{"worktree.mode":"off"}}` locks that choice.
`lockedBy` is null or `{"level":"organisation","file":"<policy path>"}`. Locked settings stay in the list but are
omitted from both `questions.select` and `questions.ask`. These working-tree defaults and locks are used only by
`settings` output and `settings set` refusals. The lock advises and never changes a run. Engine, signals and pull-request
steps load only the personal file, validate `worktree.mode`, and read `pullRequest.hold` and `owner.away` only there.
`owner.away` uses `{"owner":{"away":"10m"}}`, not an object with an `after` field.
Only the owner enables it, in a terminal or through confirmation while away answers are off. The wait counts from the first asked time, even when enabled later.
No gate enforces a worktree mode. Outside git, only personal choices and defaults apply.

**Proposed (#532).** The settings guard may treat a guarded key as data in a narrowly parsed shell command.
This skips only the extra key-mention match; the normal tool guard still checks the command, its workdir,
runners, links and write scope. It does not prove that the command has no side effects. Unknown commands,
GitHub CLI calls, Git options, redirects, assignments and shell expansions do not qualify.

**Proposed (#464, #465).** The settings JSON also lists `planReview.team` and `approval.express`, after the three
keys above. `.adlc/config.json` may hold `{"planReview":{"team":true,"reviewers":["<login>",…]}}`: `team` is a
boolean, `reviewers` a list of at most 15 distinct GitHub logins; other keys refuse `config` with the key and its fix.
Team review is on for a run when personal `planReview.team` is true or the repository's `planReview.team` is true.
The repository value can only turn it on: a repository `false` or a missing key never turns off a personal `true`,
and a personal `false` does not turn off a repository `true`. The engine reads the repository section and its
reviewers from the config at the run's base commit, so a run cannot change them for itself. `settings` shows source
`repository` when the working tree's config turns it on and no personal value is set. `approval.express` is personal
only; no repository or policy key turns it on. An invalid personal settings file counts as both keys off where
they are read, and keeps the refusals that `start` and `settings` already had; without recorded team review state,
an unreadable base config does not block a person's approval. **Proposed (#532).** A confirmed setting change uses the
same settings writer and policy checks as the terminal command. A change to the shown setting or its lock after the prompt refuses.

**Proposed (#477).** An organisation policy `lock` on these two keys counts only in the direction that keeps a
check. A lock of `approval.express` to `false` or of `planReview.team` to `true` works as other locks do: `lockedBy`
names the policy, `current` is the locked value with source `organisation`, the key leaves `questions.select` and
`questions.ask`, and `settings set` refuses `setting-locked` for the other value. Unlike other keys, `settings set`
accepts the locked value itself. When the value a run reads (the personal file, and for team review also the working
tree's `.adlc/config.json`) disagrees with the lock, the setting carries a `note` naming those sources and the policy
file, and the questions offer only the locked value. A lock of `approval.express` to `true` or of `planReview.team`
to `false` is ignored: no `lockedBy`, no change to `current` or the questions, and a `note` saying the policy can lock
the key only the other way. A lock value that is not a boolean refuses `settings-invalid`, naming the policy file and
the key. No lock turns `approval.express` on. Locks stay advisory: runs never read them, and the gate's
`gate.allowExpress` (§10) and the `by: express` record remain the controls.

**Proposed (#468, #469), with session titles updated in #520.** More personal keys, listed in the settings JSON
after those above. Eval runs ignore these personal choices and use their own policies (§7.5).
They use the built-in session title rule regardless of personal overrides.

| Key | Values | Default | Effect |
|---|---|---|---|
| `pullRequest.draft` | boolean | `false` | `true` makes the `pull-request` step name `gh pr create --draft`; with a draft that team review opened (§6), `false` names `gh pr ready` and `true` leaves it a draft. The check already accepts a draft. |
| `pullRequest.titleRule` | text | empty | The planner and builder briefs, and the `minimal` and `pull-request` instructions, end with `Title rule: <text>` for commit subjects and the pull request title. |
| `branch.nameRule` | text | empty | Read and validated; how a run names a branch it creates belongs to #325, like `worktree.mode`. |
| `session.titleRule` | text with `{label}`, `{request}`, `{repo}`, `{run}` | `{label}` | Fills the label inside each root session title (§8). An explicit empty string turns title updates off. |
| `questions.level` | `default`, `close-calls`, `every-choice` | `default` | The planner brief at `plan` and `questions` adds one sentence: `close-calls` asks only questions without a clear recommended answer and records the other choices in the spec; `every-choice` asks about each choice the spec makes. Core-owned questions and the steps that signals schedule do not change. |
| `notify.waiting` | boolean | `false` | Notifications, below. |

A text value is one line of at most 200 characters with no control characters. An empty value clears the other
text rules. For session titles, a missing rule
uses `{label}`; `adlc-next settings set session.titleRule ""` writes the explicit opt-out. Other placeholders,
including `{step}`, refuse `setting-value`. `{request}` is the scrubbed first line of the request without backticks.
`{label}` uses the first `#N` or GitHub issue URL in the request, shown as `#N`, with the ticket title when known.
Otherwise it uses about six scrubbed words from the request. A running title can read
`#123 · build · Scoped review reruns`. While waiting for the owner, it starts with `⏳`, for example
`⏳ #123 · plan approval · Scoped review reruns`. A completed pull request shows `#123 · PR #470 · certified`
or `· not certified`. A recorded hold shows `#123 · certified` or `#123 · not certified` without a pull request;
otherwise a run without a PR record shows `finished`. The title reports the core's close result for the current
commit. The gate's verdict on the pull request is the authority. A stopped run shows `#123 · stopped`.
Titles fit 80 characters: shorten the label with `…`, never the state.

**Notifications (#469, proposed).** With `notify.waiting` on, in a real run, the core sends one notification when the
run starts waiting for its owner or an engineer (a planning or intent question, plan approval, team review, a
handover), and one when it finishes. It does not repeat while the same questions stay open, and a stop sends none.
The title is `adlc-next: <repository folder name>`; the text is the ticket title (before the plan, the request's
first line), then `waits for <what>` or `finished`, shortened like `sessionTitle`. It never includes question text,
code, paths or command output. When the adapter reports `notifications` (§8), the reply carries
`notification: {title, text}` for the harness to show. Otherwise the core runs `ADLC_NEXT_NOTIFIER` when it is set,
with the title and text as two arguments and no shell, or on macOS `osascript` with the same two arguments; elsewhere
nothing is sent. A notifier gets five seconds; its failure never fails the operation. The log records a `notified`
event with the moment and whether it was sent. State keeps the last notified moment.

An unreadable file, invalid JSON, duplicate key at the top level or in a touched section, non-object,
non-boolean `pullRequest.hold`, invalid `worktree.mode` or invalid `owner.away` refuses
`settings-invalid`, naming the file and key to fix. Setting an unknown key refuses `setting-unknown` with the known keys;
an invalid value refuses `setting-value` with allowed values; a locked key refuses `setting-locked`, naming the level,
policy file and who to ask. A missing policy file names `.adlc/config.json` and tells the person to create the file or
remove `policy`; a symlinked policy file or a real path outside the repository refuses. These errors do not block runs.
`settings set` accepts a value or option label, ignoring case. It creates missing folders
and atomically writes a same-folder temporary file, syncs it, then renames it, keeping existing permissions and unknown
keys in their original order. Untouched member values keep their bytes; the touched section may be reformatted.
A choice equal to the effective value still writes the personal choice; only an equal value already in the personal
file reports `unchanged` and writes nothing. A personal-file symlink to a regular file writes the resolved target
atomically in its own folder; a dangling or non-file target refuses with a recovery action.
After rename, the settings folder is synced best effort on Unix; failed writes remove the temporary file.
An empty `ADLC_NEXT_SETTINGS` refuses writes and tells the person to unset it.

Finding the policy (**decided**): the repository's `.adlc/config.json` names the policy file with `policy`. The gate
reads that setting from the protected base branch, never from the change under review, so a change cannot point its own
gate at a weaker policy. A repository that drops the setting has no organisation lock; code-owner review of
`.adlc/config.json` guards against that. Personal settings cannot name a policy.

Defaults (**decided**): gate mode `warn`; consent guard off; no allowed-models list; no spend limit; `worktree.mode` is
`reuse` (behaviour in #325);
the tool does not merge.

Signing defaults to `git`, using the person's normal GPG or SSH git signing configuration without overriding it.
When `.adlc/config.json` cannot be parsed as JSON, `adlc-next approve`, the run's closing statement and the approval
check treat signing as `git` mode and warn on stderr, naming the file and parse error.
A file that parses with an invalid `signing` section is refused; `verify` refuses an unparsable file rather than
falling back; the full gate reads the protected base branch's config.

Models (**decided**): the core names roles (`planner`, `builder`, `reviewer.<id>`, `verifier`, `fixer`,
`second-opinion`, `judge`). A role points to a strength (`cheap`, `mid`, `frontier`) or to a model. The policy maps each
strength to a model per provider and may set an effort level. Each step that only reads a packet can run through a
provider (in parallel, with its cost counted) or through the harness, so that plan credits can be used.
The built-in model settings equal the settings `init` writes. Both use one shared default list, checked offline
against the saved gateway catalogue.
The eval-only `eval-owner` is not a configurable role. Its model and brief come only from the
process-start eval config (§7.5), with no repository strength or effort override.

## 13. A run's state

Eval runs alone store `eval: true`, `interventions` and `eval.json` (§7.5). Open and finished real runs omit `eval`
and `stopped`. Stopped runs, real or eval, store `stopped: {by, moment, policy, question, reason}`
and clear questions. Real stops use `by: owner`; an eval policy uses `by: eval`. A person's answer
to a stop question records a reason naming that moment, not just the answer `stop`.
This clarifies the PR 1 plan's omission rule: the eval mark, intervention counts and eval record are eval-only;
the stop record is shared with real stopped runs. The immutable mode must agree with the process,
the eval record and every existing statement. Real processes inspect only the chain tip for the
eval mark; append and normal evidence checks still reject mixed chains.

- `state.json` keeps `asked`, first asked Unix milliseconds by planning question id. Answers hold `by`
  (`owner`, `away`, `eval` or, **Proposed #465**, `express`, defaulting to `owner` for older state) and `at` (Unix milliseconds).
  `away-answer` log events record `ts`, `question`, `answer` and `setting`.
  `away-answer-replaced` records the time, question and replacement answer.
  `eval-answer` records `ts`, `moment`, `policy`, `question` and `answer`; eval approval adds `commit`.
  `eval-stop` records `ts` and the terminal `stopped` record (§7.5).
  `eval-question-denied` records `ts` but not the prompt text (§7.5).
  All three events include `interventions`, keyed by moment and policy for answers and stops, or by
  `harness-question` and `deny` for tool denials. `owner-model` answers also record `cause` (null on
  success); fallback stops name the cause in `stopped.reason`.
  `planning_questions` retains each original planner question, including the options checked for a late answer.
  **Proposed (#501).** An answer whose number picked an option also has `reply`, the owner's words as submitted;
  older state without it stays readable.

- **Proposed (#324).** `state.json` stores `existingWork` for these runs. Before the first `done` of `plan`, it has
  only the local binding and commit list; that `done` adds owner and intent. State also keeps the starting `tree`,
  which is not copied to the ticket or existing-work evidence. `intent.txt` is the capped, quoted source text (§7.2).
  `base-proof.json` holds structured proof evidence, not output. Before returning a packet the core refuses
  `signals-state` if `state.json` and saved signals disagree on existing work, or if the checked chain claims it
  but state does not. A new run need not have statements yet. Full `done` checks also verify signal digests and base.

**Dashboard derivation (#332).** The snapshot is a view of `state.json` and counted `log.jsonl` timestamps, not stored
state. Count requests `start`, `next`, `done`, `answer`, `turn-ended` and `stop`, plus event and certificate lines.
Do not count `status`, `why` or tool polling. Refused calls of the counted verbs still count as events.
Ignore incomplete or malformed log lines. `started` is the first counted timestamp, `lastEvent` the latest, and
`stepSince` the first accepted packet naming the current step after a change. Repeated packets do not reset it.
Unknown timestamps use zero; future events have age zero. A missing or unreadable saved schedule displays no steps
and never changes whether a run is guarded or may advance.

Derive states in this order:

1. Stopped runs have no row. Finished runs are `done`; `finished` is the first counted entry whose reply says
   `finished:true` or `status:finished`, or is an accepted packet with `step:null` and a completed `position:[n,n]`.
   Older logs without that marker use their first counted timestamp (zero when
   unknown). Later requests never move the finish time.
2. An open run with a `handover-*` question is `failed`; there is no failed run status. Unreadable `state.json` also
   yields a failed row with request `(state unreadable)`, no branch, no session and unknown timestamps.
3. Open runs waiting for `owner` or `engineer` are `waiting`. `waitingSince` is the first counted entry after the last
   accepted answer whose reply lists a still-open question. Without such a reply, use that accepted answer's timestamp,
   or the first counted timestamp if there is no accepted answer. This fixed fallback also covers questions saved by
   a refused call that returned no question packet. Later refusals never move it. An unanswered wait never ages into
   stalled or abandoned. Only derived `waiting` rows have a non-null `waitingSince`.
4. Runs waiting for `agent` or `ci` become `stalled` after 30 minutes without an event and `abandoned` after 7 days.
5. Otherwise, runs are `working` before 5 minutes and `idle` from 5 minutes without an event. Server data comes later.

Hide done rows 24 hours after their fixed finish time and hide abandoned rows unless `--all`. Count these in
`hidden.done` and `hidden.abandoned`. Hide failed rows when stopped or when any newer run id exists on the same
repository and branch, even if that newer run has since stopped. A new event clears stalled; answering clears waiting.
Skip stopped runs before opening their logs. Without `--all`, also skip the log of a finished run whose `state.json`
modification time is at least 24 hours old, counting it directly in `hidden.done`. `--all` reads those finished logs.

Order groups as waiting, stalled+failed, working+idle, done, abandoned. Waiting sorts by `waitingSince` ascending;
stalled+failed and abandoned by `lastEvent` ascending; active by `lastEvent` descending; done by finish descending.
Break ties by run id, then shared git folder. Snapshots have no previous order. For later refreshes the pure ordering
function accepts state-qualified row keys: unchanged rows retain their relative order; new or changed rows enter by
their sort key. A state change invalidates a saved position even within the same group.

- **Proposed (#200).** `review.json` adds phase `answering`, with no new fields. The first reviewer without a passed
  result is current. Each `<state dir>/review-packet-<id>.txt` holds the full prepared instructions, response schema
  and scrubbed change packet. Every packet is size-checked before any packet file is written. Answers are flat files
  at `.adlc/changes/<run>/review-r<round>-<id>.json`; only the current answer is in `mayWrite`. Until every reviewer
  answers, `to` stays the packet tree and only this round's answers may differ from it. Refused answers leave saved
  review state unchanged. Answer files are capped at 64 KiB. Raw or decoded finding text that the secret or diff-copy
  scrubbers would change is refused, not silently normalized while the branch keeps the unsafe original. Duplicate
  fields are refused by validating the original JSON against the strict findings schema. When the
  last answer arrives, re-parse every answer from the final tree before accepting the round. Once all pass validation,
  the reviewed tree includes the answers and the normal loop resumes. In `verifying` and `fixing`, the run's
  `.adlc/changes/<run>/review-r*-*.json` answer files are frozen, including earlier rounds.
  `review-model-r<round>-<id>.json` in the state folder records the mapped gateway model of each issued reviewer
  dispatch, or `null` when its model was unmapped. A missing record also means unknown model and missing family
  independence; it must not silently become the configured other-family model.

- **Proposed (#464).** `plan-review.json` (`adlc.plan-review/1`) in the run's state folder holds the team review of the
  current covered plan: `digest`, `commit`, `number`, `url`, `reviewers`, `state` (`waiting`, `approved`, `skipped` or
  `failed`), `openedAt`, `checkedAt` and, when known, `approvedBy` or `error`. A new covered digest replaces it. The
  log adds `plan-review-opened`, `plan-review-approved` (with the login and commit), `plan-review-skipped` and
  `plan-review-failed` events. Answers keep `by: express` for an express approval (§6). It is run state, not a
  statement; the gate does not read it.

- `state.json` stores the latest adapter `harness` report. Older state without it loads as no report. A valid report
  on `next` replaces it before building the packet; an invalid report changes no run state.

- `state.json` stores `sessions`: holders and their known ancestors recorded at start or adoption. Older state without
  it counts `session` alone. At lookup, recorded ancestors of every member count too. Parent walks stop at 32 links or
  a repeated session. `tool-before` does not save run state.
- `state.json` stores `root_session`, the title owner set at start or moved on `next` from outside the run's
  session tree. Adopting a child does not change it. The
  `session-adopted` event records `from`, `to`, `role` and `step`; role and step describe the open dispatch
  before the adopting call and are `null` when unknown.

- `state.json` stores `builder`: the session that adopted the run through `next`, `done` or `answer` as a direct child
  of the previous holder while `test-first`, `build`, `static-checks` or `mutation` was open.
  An already named builder keeps its naming step; its children and descendants do not replace it.
  `builderStep` records the step where it was named. Both fields are optional; older state has neither.

- **Proposed (#15).** `pull-request.json` (`adlc.pull-request/1`) records `number`, `url`, `headRef` and `headSha`
  after the pull-request check passes. The log adds a `pull-request` event with its number and URL. This is run
  state, not a statement or merge authorization.

- Kept under the git directory shared by all worktrees: `adlc-next/runs/<ticket id>/state.json` and `log.jsonl`
  (**decided**). The log holds every request and its answer.
- **Proposed (#234, S0).** Each request line also has `ms`, the core's time from receipt to the log write. For a
  terminal stop it starts after the person confirms.
  A `done` line has `phases`, phase names with milliseconds, and `commands`, one `{step, id, kind, ms, exit}`
  for each command its check started or refused, at most 1000, with `commandsDropped` above that. Phases are
  `lock`, `clean-before`, `check`, `clean-after`, `statement`, `signals`, `publish`, `certificate` and `packet`;
  phases that did not run are absent. Command kinds are `test`, `check`, `static`, `format`, `baseline`, `mutant`,
  `syntax` and `other`. Exit is a code, `"signal"`, `"timeout"` or `"not-run"`.
  A refused line has `cause`, a stable short id, and `causes` when there are several. The reply does not carry them.
  Causes are listed in [`timing.rs`](../crates/adlc-core/src/timing.rs). Adding one is additive; renaming one is a
  contract change. Readers ignore fields they do not know. A field missing from an older line is unknown, not zero.
  Command text is never copied into these fields.
  [`lifecycle.rs`](../crates/adlc-core/tests/lifecycle.rs)'s `every_logged_request_has_ms`,
  `done_line_has_phases_and_commands`, `refusal_cause_is_logged_and_the_reply_is_unchanged` and
  `status_reports_step_timing_and_old_logs_are_unknown` pin these additions.
  [`command.rs`](../crates/adlc-packs/tests/command.rs)'s
  `recording_lists_each_command_with_kind_id_ms_and_exit`, `refused_command_is_recorded_as_not_run_with_cause`
  and `commands_outside_a_recording_are_not_kept` pin command recording.
  [`steps.rs`](../crates/adlc-packs/tests/steps.rs)'s `build_records_the_test_and_each_check` and
  `failed_check_and_failed_test_note_both_causes`, plus
  [`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs)'s
  `mutation_records_baseline_mutant_and_syntax_kinds`, pin command kinds and causes.
  [`commit_plan_files.rs`](../crates/adlc-core/tests/commit_plan_files.rs)'s
  `run_field_rewrite_refusal_has_cause_run_fields_updated` pins the run-field refusal.
  [`dashboard.rs`](../crates/adlc-core/tests/dashboard.rs)'s `timing_fields_do_not_change_the_snapshot` pins
  reader compatibility.
- **Proposed (#240).** A confirmed stop appends `{"ts":…, "request":{"op":"stop","session":"cli","run":"T-…","source":"terminal"}, "reply":{…}}`
  with the stop reply from §7.1. Cancelled or refused stops leave state and log unchanged. **Proposed (#532).** A chat
  stop records the answering session and `source: chat`; a team-review skip records its covered digest and chat source.
- Build and static checks take frozen tests and config from the last passing test-first or base-proof (**Proposed #324**) statement's subject commit,
  and the built tree from the last passing build statement (or a fresh checked minimal run). `frozen.json`
  and `built.json` are caches, not authority: dropping a frozen path or replacing its hash refuses; replacing a build
  cache cannot skip build checks for a different tree. A scheduled test-first or base-proof needs a passing statement before build
  or static checks. [The decision](decisions/0059-forged-run-state.md) records the local trust limits.
- `ticket-seal.json` (`adlc.ticket-seal/1`) records the relative `path`, whole-file `sha256`, `frozen` flag and last
  core-owned `runFields`. Owner-answer recording and draft acceptance preserve that core-owned baseline. Only a core
  run-field update replaces it. The digest is enforced before every non-planning check, not only after the freeze.
  Once frozen it must also agree with the ticket entry in `frozen.json`.
  An update with equal values keeps the ticket bytes and still records `runFields`.
- `ticket-sealed.json` holds the exact last sealed ticket bytes. The core replaces it atomically before updating
  `ticket-seal.json`. It is a restore copy only when its digest matches that seal; a missing or torn copy requires
  restoring run state or starting a new run. Neither file is rewritten after the freeze boundary.
- `ticket-lock.json` independently records that the ticket crossed the freeze boundary. Missing or inconsistent seal
  state after that point refuses the check and requires restoring run state or starting a new run; deleting both
  `frozen.json` and `ticket-seal.json` cannot create a new unfrozen seal. Before that boundary, an authorized planning
  step may initialize a seal; a non-planning step with an unsealed ticket must first finish planning and approval.
  No core or planner write may re-seal the ticket after this boundary.
- `current-approval.json` records the approval request and phase. Its change phase permits the dispatched planner to
  write the draft until the next approval request or a person's approval, but only before the ticket is frozen;
  ordinary approval waiting does not.
- `state.json` holds `signals_sha256` and `previous_signals_sha256`. Before replacing `signals.json`, the core saves
  its new digest and the digest of the previous file without saving unfinished workflow progress. Either digest is
  accepted during recovery. A refused operation may roll back workflow progress, but not this digest transition.
  This keeps the run resumable across a refusal or a crash on either side of the signals-file rename.
- The unkeyed digest detects edits to `signals.json` alone. The path rules guard `state.json`; they are not a sandbox.
  The validated statement chain independently keeps supported pending mutation and review checks scheduled, even if
  both files and their digest are edited. Pack checks derive `tests_required` from checked run signals and that chain.
- Runs started before signal digests were introduced must be restarted. A missing digest refuses `done`; its next
  action asks the owner to archive the old run folder and start a new run. Optional legacy base metadata remains
  readable only when the run has a digest; it is not a migration path for runs without one.
- Copied to `refs/adlc/runs/<ticket id>` on push.
- A new session resumes with `/adlc-next` and no other text (**decided**, spike 6).
- Heavy steps (builds, test suites, mutation) take a machine-wide lock. A waiting run says what it waits for.

## 14. Lesson records

Written by the core at the end of a run, with no extra model call (**decided**):

```json
{ "schema": "adlc.lesson/1", "ticket": "T-…", "kind": "finding-confirmed", "category": "state-and-races",
  "reviewer": "correctness", "severity": "medium", "where": { "path": "src/x.ts", "line": 42 },
  "text": "…", "evidence": "sha256:…" }
```

`kind` is `finding-confirmed`, `finding-dismissed`, `correction` (an answer misread, a plan sent back), `unsure-signal`
or `process` (a stalled run, a limit reached, a step that found nothing). The core only writes these records. Grouping
and reporting happen outside it (**decided**).

## 15. Versions and tests

- Every file and statement carries a `schema` with a major version. The core reads the current and the previous major.
- A change to this contract needs a decision record and a change to the conformance suite in the same pull request.
- Each section maps to a test layer:

| Section | Layer |
|---|---|
| Signals, path rules, secret scrub, statement checks | Rule vectors |
| Steps, refusals, `done` rules, resume | Lifecycle scenarios with a scripted stand-in for the model |
| Existing work (**Proposed #324**) | `existing-work/` rule vectors; core, pack and gate scenarios |
| Packs | Language-pack test repositories |
| Lint rules | Rule vectors |
| Adapter | Adapter conformance, one scripted run per harness |
| The whole run | End-to-end tasks with real models, inside the turn budgets |

## 16. To verify

- The patch-id binding of a certificate across a rebase and a merge of the base branch.
- The CI-only mirror, and protection of refs.
- Pull requests from a fork.
- Signing a build, in the real repository.
- The four harnesses other than OpenCode, each with a real run.
- A reviewer that works from a packet against one with read access, on the review evals.
- The cost of always dispatching a planner and a builder. Spike 6 only tested the main agent doing the work, at 8 turns
  and 9 cents per run.
- Whether an advisor check before approval catches wrong plans often enough to pay for itself.
